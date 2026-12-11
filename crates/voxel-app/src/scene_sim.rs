//! The test scene's simulation, and its hand-over to the renderer: the
//! one place the two sides meet. (`voxel-sim` steps bodies and publishes
//! where they are; `voxel-engine` draws bodies it is given.)

use crate::live::Live;
use crate::viewer_tools::{DigEffects, ViewerTools};
use anyhow::Result;
use glam::{DVec3, Quat, Vec3};
use std::sync::Arc;
use voxel_engine::bodies::BodyInstance;
use voxel_engine::gas::GasPuff;
use voxel_engine::material::MaterialRegistry;
use voxel_engine::source::VoxelSource;
use voxel_scene::Scene;
use voxel_sim::app::Sim;
use voxel_engine::edit::Edited;
use voxel_sim::data::BodyLibrary;
use voxel_sim::ecs::World;
use voxel_sim::gas::GasKinds;
use voxel_sim::physics::{BodyBundle, Matters, RigidBody};
use voxel_sim::runner::Snapshot;
use voxel_sim::shape::VoxelShape;
use voxel_sim::voxels::Phase;
use voxel_sim::VOXEL_M;

/// The most bodies the scene's simulation is given to step (see
/// `Change::apply`).
const BODIES_MOST: usize = 2400;
/// ... and of those, the most that are things come down whole (trees):
/// each is drawn from its whole model while it is a body (seventy-four
/// of them, 0.27 ms of a frame), which is what this is for - to step,
/// a felled tree is now little more than a piece. (Thirty blasts in a
/// row across the forested hillside, two seconds apart, 2026-12-09:
/// sixty-eight to seventy-one trees brought down and let come to rest,
/// never more than 18 of them bodies at once, physics at most 16.5 ms
/// a step on a machine with nothing else to do. Before - felled trees
/// felt with every cell of their surface, and for that written into
/// the world two seconds after they fell, wherever they were: 26 at
/// once, and 33 ms.)
///
/// What a blast fells past this many is not made a body: it goes in
/// the blast, as rubble thrown up where it stood (`Breaker::fallen`) -
/// at the moment of the blast, not later from where it lay. Every tree
/// that is made a body is a body until it lies and is written
/// (`rubble::Fallen`): none is taken away.
const WHOLES_MOST: usize = 96;

/// The most pieces of what blasts broke that are bodies at once: the
/// slots there are for their models (`Breaker::new`).
const PIECES_MOST: usize = 416;

/// A scene's simulation, and with it what digs, builds and breaks in the
/// scene's world.
pub struct Simulated {
    pub sim: Sim,
    pub mirror: voxel_scene::mirror::Mirror,
    /// The kinds of body there are to spawn, and their models.
    pub library: BodyLibrary,
    /// The boxes of the world's voxels the simulation changes - rubble
    /// come to rest, liquid that has run: take them (`std::mem::take`)
    /// and tell the streamer of each. (Beside frames that is a [`Live`]'s
    /// to do: `Live::changed`.)
    pub settled: voxel_scene::Changed,
    pub breaker: Breaker,
}

/// Tool bindings resolved against this running simulation.
struct DigGases { smoke: Option<u32>, dust: Option<u32> }
struct PourTool(std::result::Result<(), String>);

/// The simulation `scene` asks for (the parts its `sim` table names, of
/// its own voxels and materials: `Scene::simulation`), with a [`Breaker`]
/// for it. Everything that simulates a scene - the viewer, a picture
/// with bodies in it, each of the simulation's tests - begins here, so
/// that all of them step the same simulation. (The first two hand it to
/// a [`Live`], which steps it, or has it stepped, beside their frames; a
/// test keeps it and steps it by hand.)
///
/// (The breaker is made here and not by the scene because it is this
/// program's still: it becomes the engine's when it moves beside the
/// simulation. It takes what it must know of the scene's materials from
/// the simulation just made, not from a second reading of anything.)
pub fn simulation(scene: &Scene) -> Result<Simulated> {
    let mut of = scene.simulation()?;
    let breaker = prepare_tools(scene, &mut of)?;
    Ok(Simulated { mirror: of.mirror, sim: of.sim, library: of.library, settled: of.settled, breaker })
}

/// Bind the viewer tools to this simulation before its stepping thread starts.
pub fn prepare_tools(scene: &Scene, of: &mut voxel_scene::Simulation) -> Result<Breaker> {
    let sim = &mut of.sim;
    let tools = ViewerTools::read(scene)?;
    let gas = |name: &str| {
        sim.world.has_resource::<GasKinds>().then(|| sim.world.resource::<GasKinds>().named(name)).flatten()
    };
    let gases = DigGases { smoke: gas(&tools.dig.smoke), dust: gas(&tools.dig.dust) };
    sim.world.insert_resource(gases);
    let sheet = sim.world.has_resource::<voxel_sim::sheet::Sheeted>().then(|| sim.world.resource::<voxel_sim::sheet::Sheeted>().material);
    sim.world.insert_resource(PourTool(tools.check_pour(scene, sheet).map_err(|error| error.to_string())));
    Breaker::new(sim, scene.voxels()?, scene.materials(), of.library.models.len())
}

/// A change made to the world, for whoever draws it: the box of voxels
/// that changed (tell the streamer), and the models of what broke off
/// (give them to the body renderer: slot, and the shape).
pub struct Change {
    pub lo: [i64; 3],
    pub hi: [i64; 3],
    pub models: Vec<(usize, Arc<VoxelShape>)>,
    /// What the simulation is to be told (see [`Change::apply`]).
    bodies: Vec<BodyBundle>,
    /// A blast that throws what already lies about: where (metres), how
    /// far it reaches, how fast it throws what is beside it.
    blast: Option<(DVec3, f32, f32)>,
    /// What was broken, for whoever shows it to throw up as rubble: most
    /// of what a dig takes out is too small to be bodies.
    pub thrown: Vec<Thrown>,
    /// Where liquid has room to run into for it.
    wet: Wet,
    /// A dig's own change (and how long the digging took, ms), or what a
    /// dig cut loose.
    pub dug: Option<f32>,
    /// How many things came loose whole (a tree, as one body).
    pub wholes: usize,
    /// With this the simulation has been told all of a dig (see
    /// `Edited::begin`): whose, and which.
    told: Option<(Arc<Edited>, u64)>,
    nothing: bool,
    /// The dust and smoke a dig lets out: where its middle is (metres)
    /// and how wide it was. They go with the dig's own change, into the
    /// crater it has made.
    /// (They were let out when the dig was asked for - at the key press -
    /// and the crater came when the dig's thread was done, a third of a
    /// second later for a large one: the gas was put into what air there
    /// was over whole ground, a thick half-ball, and then the pit opened
    /// under it.)
    gases: Option<(DVec3, f32)>,
    /// The slots its pieces' models are in (see [`Slots`]).
    slots: Option<Arc<voxel_sim::rubble::Slots>>,
}

/// Where a change has made room for liquid to run into.
#[derive(Clone, Copy, Debug)]
enum Wet {
    Nowhere,
    /// Anywhere about the voxels `lo..=hi`.
    Box([i64; 3], [i64; 3]),
    /// At the rim of a ball taken out (middle and radius, voxels).
    Ball([f64; 3], f64),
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

/// What a dig of `radius` metres throws up at once, of the scene's
/// effects by name, each with its scale: dust from a spade, smoke and
/// dust from a blast, and from a great one the cloud that goes with it.
pub fn dig_throws(dig: &DigEffects, radius: f32) -> Vec<(&str, f32)> {
    if radius < 5.0 {
        // (its dust and smoke are gases: `dig_gases`)
        Vec::new()
    } else {
        let s = (radius / 4.0).min(10.0);
        vec![(&dig.flash, s), (&dig.fire, s)]
    }
}

/// The gases a dig of `radius` metres lets out, of the simulation's kinds
/// by name: how many cubic metres of each (at density 1), within how far
/// of the middle of the dig, and how hot (0..1). A spade raises dust; a
/// blast, smoke that goes up and dust that hangs about and settles.
fn dig_gases(gases: &DigGases, radius: f32) -> Vec<(Option<u32>, f32, f32, f32)> {
    let r3 = radius * radius * radius;
    if radius < 1.5 {
        vec![(gases.dust, 2.5 * r3, radius, 0.15)]
    } else if radius < 5.0 {
        vec![(gases.smoke, 1.5 * r3, 0.7 * radius, 1.0), (gases.dust, 2.0 * r3, radius, 0.3)]
    } else {
        vec![(gases.smoke, 1.0 * r3, 0.6 * radius, 1.0), (gases.dust, 1.2 * r3, radius, 0.35)]
    }
}

/// Let the gases of a dig of `radius` metres out at `at` (metres).
fn let_out(world: &mut World, at: DVec3, radius: f32) {
    let emissions = dig_gases(&world.resource::<DigGases>(), radius);
    for (kind, cubic_m, within, heat) in emissions {
        if let Some(kind) = kind {
            voxel_sim::gas::emit(world, kind, at, cubic_m, within, heat);
        }
    }
}

/// What the gases cost, the last step they were stepped in: nothing, in a
/// simulation whose scene names none.
pub fn gas_stats(world: &World) -> voxel_sim::gas::GasStats {
    if world.has_resource::<voxel_sim::gas::GasStats>() {
        *world.resource::<voxel_sim::gas::GasStats>()
    } else {
        Default::default()
    }
}

/// Where the sun stands and how the wind blows, for the gases.
pub fn set_sky(world: &mut World, sun: Vec3, wind: Vec3) {
    world.insert_resource(voxel_sim::gas::GasSun(sun.to_array()));
    world.insert_resource(voxel_sim::gas::GasWind(wind.to_array()));
}

/// The tiles of liquid lying in sheets, as the renderer takes them.
///
/// (The simulation now says more of a tile than the renderer's
/// `SheetTile` holds - `deep`, `held`, `film`, `level`, `runs`, `taken`:
/// see `voxel_sim::sheet::SheetShot` - and gives a surface over the
/// cells the world's own liquid is held over, where it gave none. Until
/// what draws sheets takes those, it is handed what it always was: no
/// surface over a held cell. That is a copy of the tile's surfaces,
/// made once for each version of a tile that has held cells and kept.)
pub fn sheet_tiles(snap: &Snapshot) -> Vec<voxel_engine::sheet::SheetTile> {
    // (A tile with no surface at all - one that says only that the
    // world's water is gone from it, `taken` and run dry - is left out
    // until the pass that lays sheets in can leave the world's water
    // out: it has no cells to send.)
    snap.sheets
        .iter()
        .filter(|t| t.span[0].is_finite() && t.span[0] <= t.span[1])
        .map(|t| voxel_engine::sheet::SheetTile {
            key: t.key,
            version: t.version,
            cell_m: t.cell_m,
            span: t.span,
            top: t.top.clone(),
            deep: t.deep.clone(),
            held: t.held.clone(),
            film: t.film.clone(),
            level: t.level,
            runs: t.runs,
            taken: t.taken,
        })
        .collect()
}

/// Liquid comes out of the ground at `at` from now on, `m3_s` cubic
/// metres a second (see `voxel_sim::sheet`).
pub fn spring(world: &mut World, at: DVec3, m3_s: f32) {
    if !world.has_resource::<voxel_sim::sheet::Sheeted>() {
        return;
    }
    world.resource_mut::<voxel_sim::sheet::Sheeted>().spring(at.to_array(), m3_s);
}

/// A ball of water `radius` metres let go with its middle at `at`: it
/// lies where it comes down as a sheet, and runs. Returns how much that
/// is, cubic metres. (No voxel of the world is made water for it: liquid
/// in the open is the sheets' - `voxel_sim::fluid`. It used to be put
/// into the edit layer as a ball of voxels, and run a voxel at a time.)
pub fn pour(world: &mut World, at: DVec3, radius: f32) -> Result<f64> {
    if let Err(reason) = &world.resource::<PourTool>().0 {
        anyhow::bail!("{reason}");
    }
    Ok(world.resource_mut::<voxel_sim::sheet::Sheeted>().pour_ball(at.to_array(), radius as f64))
}

/// The simulation's gases as the renderer takes them: the grids they are
/// shown in. `on`: how far the simulation is past the snapshot's step,
/// in steps (as bodies are shown: `Snapshot::alpha`) - the gases are
/// drawn as they were that long after the state before their last.
pub fn puffs(snap: &Snapshot, on: f32) -> Vec<GasPuff> {
    let v = voxel_sim::VOXEL_M as f64;
    snap.gases
        .iter()
        .map(|g| GasPuff {
            id: g.id,
            version: g.version,
            origin_m: g.origin.map(|o| o as f64 * v),
            cell_m: g.cell as f32 * voxel_sim::VOXEL_M,
            lo: g.lo,
            hi: g.hi,
            full: voxel_sim::gas::SHOWN_FULL,
            between: ((snap.step.saturating_sub(g.since) as f32 + on) * snap.dt / g.over.max(1e-6)).clamp(0.0, 1.0),
            clock_s: (snap.step as f64 + on as f64) * snap.dt as f64,
            drift: g.drift,
            cells: g.cells.clone(),
            tints: g.tints.clone(),
        })
        .collect()
}

/// Begin the rubble of `thrown`, by `burst` (effect, where, scale): of
/// the scene's effects named "rubble ...", the one nearest in colour -
/// voxel-sized bits - and, for what a blast broke, of those named
/// "debris ..." too: lumps, to be seen from as far off as a blast is.
pub fn throw_rubble(
    dig: &DigEffects,
    effects: &voxel_engine::effects::Effects,
    thrown: &[Thrown],
    mut burst: impl FnMut(usize, [f64; 3], f32),
) {
    use voxel_engine::effects::{EmitShape, ParticleEffect};
    for t in thrown {
        let shown = t.colour.map(|c| c.max(0.0).powf(1.0 / 2.2));
        let nearest = |kind: &str| {
            effects.particle_effects.iter().enumerate().filter(|(_, e)| e.name.starts_with(kind)).min_by(|a, b| {
                let d = |e: &ParticleEffect| -> f32 { (0..3).map(|i| (e.color[0][i] - shown[i]).powi(2)).sum() };
                d(a.1).total_cmp(&d(b.1))
            })
        };
        let wide = |fx: &ParticleEffect| match fx.shape {
            EmitShape::Sphere(r) => r.max(0.05),
            _ => 0.6,
        };
        // (as wide as what was broken; no more bits than there were
        // voxels, nor than a burst can well hold)
        if let Some((effect, fx)) = nearest(&dig.bits) {
            let scale = (t.radius / wide(fx)).min(t.voxels as f32 / fx.burst.max(1) as f32).clamp(0.05, 6.0);
            burst(effect, t.at, scale);
        }
        if t.radius >= 3.0 {
            if let Some((effect, fx)) = nearest(&dig.lumps) {
                burst(effect, t.at, (t.radius / wide(fx)).clamp(0.5, 10.0));
            }
        }
    }
}

impl Change {
    /// Is it of nothing that shows - a dig that cut nothing loose saying
    /// so, for the simulation alone? ([`Change::apply`] it all the same:
    /// until then nothing settles into the world about that dig.)
    pub fn nothing(&self) -> bool {
        self.nothing
    }

    /// The simulation's part of it: the world there is asked about
    /// afresh, what lay near is woken, and the pieces are put in.
    pub fn apply(self, world: &mut World) {
        // (when this returns: what settles may be written there again)
        struct Told(Option<(Arc<Edited>, u64)>);
        impl Drop for Told {
            fn drop(&mut self) {
                if let Some((edits, id)) = self.0.take() {
                    edits.told(id);
                }
            }
        }
        let _told = Told(self.told.clone());
        voxel_sim::physics::world_changed(world, self.lo, self.hi);
        voxel_sim::soft::wake_near(world, self.lo, self.hi);
        // (what was in a gas's way there may be gone, or new)
        voxel_sim::gas::world_changed(world, self.lo, self.hi);
        // (and the ground under liquid lying in sheets there is another:
        // a shore dug through lets the lake out, a bank thrown up stops
        // a stream. Never said before this, nothing a dig or a blast did
        // reached a sheet: it lay over the crater as over the ground
        // that had been there.)
        voxel_sim::sheet::disturbed(world, self.lo, self.hi);
        // (... and into what is open there now, the dust and smoke of
        // the dig that opened it)
        if let Some((at, radius)) = self.gases {
            let_out(world, at + DVec3::Y * 0.2, radius);
        }
        match self.wet {
            Wet::Nowhere => {}
            Wet::Box(lo, hi) => voxel_sim::fluid::disturbed(world, lo, hi),
            Wet::Ball(c, r) => voxel_sim::fluid::disturbed_ball(world, c, r),
        }
        // (before the pieces are put in: they have their own way to go)
        if let Some((at, reach, speed)) = self.blast {
            voxel_sim::physics::blast(world, at, reach, speed);
        }
        if self.bodies.is_empty() {
            return;
        }
        // (a body that is one of the world's prefabs has no slot: there
        // may be any number of a kind)
        let prefab = voxel_engine::bodies::PREFAB_BASE;
        // (pieces are rubble: once they lie still they are ground again)
        let settles = world.has_resource::<voxel_sim::rubble::Settling>();
        // No more bodies than the simulation steps in its time. A blast
        // is given no more pieces than there are slots free for their
        // models (`Breaker::fallen`), and this is the guard behind that:
        // past so many bodies of every kind, only so many of a change's
        // pieces are put in - what came down whole first - and the rest
        // are not made bodies at all (their slots are free again), as
        // most of what a blast breaks is the rubble thrown up as
        // particles anyway. Nothing that is a body is taken out for it.
        // (Six great blasts running, before any of this: five hundred
        // pieces in the air and steps of 15-18 ms for the sixtieth of a
        // second they stand for; thirty, uncapped, would be seven
        // thousand.)
        let about = world.read::<RigidBody>().len();
        let wholes = self.bodies.iter().filter(|b| b.body.model >= prefab).count();
        let room = BODIES_MOST.saturating_sub(about).max(wholes);
        // (things that came down whole: those there is no room for
        // were made rubble where they stood, by whoever sent this -
        // `Breaker::fallen` - and this only counts what it has to)
        let down = world.read::<RigidBody>().iter().filter(|(_, b)| b.model >= prefab).count();
        let wholes_room = (2 * WHOLES_MOST).saturating_sub(down).min(wholes);
        if settles {
            world.resource_mut::<voxel_sim::rubble::Census>().dropped[1] += (wholes - wholes_room) as u32;
        }
        let mut bodies = self.bodies;
        bodies.sort_by_key(|b| b.body.model < prefab);
        bodies.drain(wholes_room..wholes);
        for (k, b) in bodies.into_iter().enumerate() {
            let whole = b.body.model >= prefab;
            let model = b.body.model;
            if k >= room {
                if let Some(slots) = &self.slots {
                    slots.give_back(model);
                }
                continue;
            }
            let e = world.spawn(b);
            if whole {
                // (it lies as it fell, and is forest floor again once it
                // lies still)
                if settles {
                    world.insert(e, voxel_sim::rubble::Fallen::of(model - prefab));
                }
                continue;
            }
            if let Some(slots) = &self.slots {
                slots.live(model);
            }
            if settles {
                world.insert(e, voxel_sim::rubble::Rubble::default());
            }
        }
        if let Some(slots) = &self.slots {
            slots.came(wholes);
        }
    }
}

/// Digs, builds and breaks: changes the world's voxels through its edit
/// layer, and makes bodies of what breaks off.
pub struct Breaker {
    edits: Arc<Edited>,
    matters: Matters,
    /// The model index of the first run-time slot, and which of them
    /// are in use.
    first: usize,
    slots: Arc<voxel_sim::rubble::Slots>,
    /// What digs are found to have cut loose comes back here, and how
    /// many searches are still out.
    fallen_tx: std::sync::mpsc::Sender<Fallen>,
    fallen_rx: std::sync::mpsc::Receiver<Fallen>,
    looking: std::cell::Cell<usize>,
    /// The colour of each material (for the rubble of what is broken).
    albedo: Arc<Vec<[f32; 3]>>,
    /// Each thing the simulation has written into the world, and where
    /// it says a thing written afloat floats no longer (`rubble`): none
    /// where nothing settles.
    settled: Option<Arc<voxel_sim::fracture::Settled>>,
    stranded: Option<Arc<std::sync::Mutex<Vec<([i64; 3], [i64; 3])>>>>,
    /// The radius of the greatest ball dug so far, voxels (see
    /// `fracture::Limits::deep`).
    greatest: Arc<std::sync::atomic::AtomicU32>,
}

/// What a dig cut loose: the box of voxels taken out of the world for it
/// (none: nothing was loose), and its pieces - where, what, and how each
/// sets off.
struct Fallen {
    touched: Option<([i64; 3], [i64; 3])>,
    pieces: Vec<(DVec3, Arc<VoxelShape>, Vec3, Vec3)>,
    /// (things that came loose whole: one of the world's prefabs each)
    whole: Vec<Whole>,
    /// (what of it is rubble)
    thrown: Vec<Thrown>,
    /// (a dig's own: what it throws of what lay about)
    blast: Option<(DVec3, f32, f32)>,
    wet: Wet,
    dug: Option<f32>,
    /// (the last of a dig: `Edited::told` of this when it is taken in)
    told: Option<u64>,
    /// (... and nothing came loose: it is said only for that)
    nothing: bool,
    /// (a dig's own: the dust and smoke it lets out - `Change::gases`)
    gases: Option<(DVec3, f32)>,
}

impl Fallen {
    fn of(touched: Option<([i64; 3], [i64; 3])>) -> Self {
        Self {
            touched,
            pieces: Vec::new(),
            whole: Vec::new(),
            thrown: Vec::new(),
            blast: None,
            wet: Wet::Nowhere,
            dug: None,
            told: None,
            nothing: false,
            gases: None,
        }
    }
}

/// A thing that came loose whole - a tree gone through at the trunk: it
/// is one of the world's prefabs, and comes down as one body, drawn from
/// the prefab's own model (but for what was cut out of it) and felt in
/// cells of four voxels.
struct Whole {
    prefab: u32,
    pos: DVec3,
    shape: Arc<VoxelShape>,
    cut: voxel_sim::physics::Cut,
    lin: Vec3,
    ang: Vec3,
    /// (what it is as rubble, if there is no room for it to come down:
    /// its wood, and what hung on that - where, how wide, the colour of
    /// it and how many voxels)
    rubble: [Thrown; 2],
}

/// Cells a whole thing is felt in, voxels; and the most of them that
/// come down whole for one dig (the rest come down in pieces).
const WHOLE_CELL: i64 = 4;
const WHOLE_MOST: usize = 48;
/// The least of a prefab's solid voxels that comes down whole: a foot or
/// two of the thinnest trunk. Less is a sliver, and comes down in pieces.
const WHOLE_LEAST: usize = 96;

/// Edge of the pieces the ground breaks into, voxels (a run-time body
/// model is at most that large: `voxel_engine::bodies::DYN_VOXELS`).
const PIECE: i64 = 8;
/// A ball of more than this radius (voxels: 2.5 m) is not gone through
/// voxel by voxel for what it breaks: pieces of it are taken here and
/// there (a crater thirty metres across is half a billion voxels).
const SAMPLED_FROM: f64 = 40.0;
/// A thing a dig cuts loose is followed as far as this many solid voxels
/// (a larger one is taken to stand) and this many slight ones (leaves),
/// and comes down in at most this many pieces.
const LOOSE_MOST: usize = 60_000;
const LOOSE_SLIGHT: usize = 400_000;
const LOOSE_PIECES: usize = 240;
/// A lump of the ground a dig has left hanging is followed as far as
/// this many cells of four voxels (two hundred and fifty cubic metres,
/// were they full): a larger one is taken to stand. (4,096 until
/// 2026-12-10: the top a crater twenty-four metres across leaves of the
/// ground between three others is of that size and more, and stood in
/// the air for it.)
const ISLAND_CELLS: usize = 16_384;

impl Breaker {
    /// For the simulation `sim` (what it writes into the world is asked
    /// again how it lies, wherever a dig changes the world near it; the
    /// slots of its pieces' models are kept count of; what each material
    /// is to a body is the simulation's own table). `statics`: how many
    /// models the body library has (the run-time ones follow them).
    pub fn new(sim: &mut Sim, edits: Arc<Edited>, registry: &MaterialRegistry, statics: usize) -> Result<Self> {
        anyhow::ensure!(sim.world.has_resource::<Matters>(), "a simulation with no physics in it: there is nothing for a dig to break");
        let matters = sim.world.resource::<Matters>().clone();
        // (A change wakes the soft things near it, whether the scene's
        // simulation has any or not - `Change::apply` - and in one that
        // does not name them, the kind itself was unknown: the first dig
        // in the yard stopped the program.)
        sim.world.register::<voxel_sim::soft::SoftBody>();
        // (416 slots: with the trees that are down, as many bodies at
        // once as there were when a piece's slot was taken from it two
        // blasts on - 408 in a run of thirty blasts - and what the
        // simulation's steps were measured with. With 512, and every
        // piece keeping its slot until it lies, there were 520 at once,
        // and thirty blasts took a quarter longer to step.)
        let slots = Arc::new(voxel_sim::rubble::Slots::new(statics as u32, (voxel_engine::bodies::MAX_MODELS - statics).min(PIECES_MOST)));
        sim.world.insert_resource(slots.clone());
        sim.on_step(voxel_sim::app::StepSet::After, voxel_sim::rubble::sweep_slots);
        let (settled, stranded) = if sim.world.has_resource::<voxel_sim::rubble::Settling>() {
            let s = sim.world.resource::<voxel_sim::rubble::Settling>();
            (Some(s.settled.clone()), Some(s.stranded.clone()))
        } else {
            (None, None)
        };
        let (fallen_tx, fallen_rx) = std::sync::mpsc::channel();
        Ok(Self {
            edits,
            matters,
            first: statics,
            slots,
            fallen_tx,
            fallen_rx,
            looking: std::cell::Cell::new(0),
            albedo: Arc::new((0..=255u8).map(|m| if (m as usize) < registry.len() { registry.albedo(m) } else { [0.4; 3] }).collect()),
            settled,
            stranded,
            greatest: Default::default(),
        })
    }

    /// The slots of the pieces' models (how many are free is the room a
    /// blast has for pieces).
    pub fn slots(&self) -> &voxel_sim::rubble::Slots {
        &self.slots
    }

    /// Each thing the simulation has written into the world.
    pub fn settled(&self) -> Option<&Arc<voxel_sim::fracture::Settled>> {
        self.settled.as_ref()
    }

    /// How far the things a dig cuts loose are followed, as digs now
    /// are.
    pub fn limits(&self) -> voxel_sim::fracture::Limits {
        limits(self.greatest.load(std::sync::atomic::Ordering::Relaxed))
    }

    /// The first voxel a look from `from` (metres) along `dir` meets,
    /// within `reach` metres: where it is entered, and the last empty
    /// place before it.
    pub fn look(&self, from: DVec3, dir: Vec3, reach: f32) -> Option<(DVec3, DVec3)> {
        let dir = dir.as_dvec3().try_normalize()?;
        let voxel_m = f64::from(VOXEL_M);
        let mut block = None;
        let mut mask = 0;
        let mut mats = [0; 64];
        let hit = voxel_engine::ray::cast(from, dir, f64::from(reach), voxel_m, |voxel| {
            let low = voxel.map(|c| c.div_euclid(4) * 4);
            if block != Some(low) {
                block = Some(low);
                mask = self.edits.sample_block(low, 1, &mut mats, &mut [0.0; 3]);
            }
            let bit = (voxel[0] - low[0]) + 4 * (voxel[1] - low[1]) + 16 * (voxel[2] - low[2]);
            let visible = mask & (1 << bit) != 0 && self.matters.0[mats[bit as usize] as usize].phase != Phase::Nothing;
            visible.then_some(())
        }).ok()??;

        // Keep the tool's half-voxel contact spacing when that point lands
        // inside the cell. A grazing ray can cross it between two samples.
        let step = voxel_m * 0.5;
        let sample = (hit.distance_m / step).ceil() * step;
        let p = from + dir * sample;
        let inside = sample <= hit.exit_m && (p / voxel_m).floor().as_i64vec3().to_array() == hit.voxel;
        let t = if inside { sample } else { (hit.distance_m + hit.exit_m) * 0.5 };
        Some((from + dir * t, from + dir * (t - voxel_m).max(0.0)))
    }

    /// Take everything within `radius` (metres) of `centre` out of the
    /// world. What was solid there breaks into pieces - at most `most`
    /// of them, the rest is rubble and dust - thrown outward at about
    /// `speed` (m/s); and whatever that cuts loose (a tree gone through
    /// at the trunk, a wall undermined) comes down.
    ///
    /// None of it is done here: reading what is there, taking it out
    /// and looking for what came loose are a thread's work, however
    /// large the ball (a spadeful was half a millisecond of a frame, a
    /// crater eight metres across a third of a second). The changes are
    /// to be had from [`Breaker::fallen`] - the dig's own first.
    pub fn dig(&self, centre: DVec3, radius: f32, speed: f32, most: usize) {
        // (From now until the simulation has been told all of it -
        // the ball, and what it cut loose, which may stand a tree's
        // height from it - nothing is to settle into the world there:
        // see `Edited::begin`.)
        let far = ((radius + 32.0) / VOXEL_M) as i64 + 1;
        let c = (centre / f64::from(VOXEL_M)).floor().as_i64vec3().to_array();
        let afoot = self.edits.begin(c.map(|v| v - far), c.map(|v| v + far));
        self.greatest.fetch_max((radius / VOXEL_M).ceil() as u32, std::sync::atomic::Ordering::Relaxed);
        let job = self.job(centre, radius, speed, most, afoot);
        self.looking.set(self.looking.get() + 2);
        std::thread::spawn(move || job.run());
    }

    fn job(&self, centre: DVec3, radius: f32, speed: f32, most: usize, afoot: u64) -> DigJob {
        DigJob {
            edits: self.edits.clone(),
            matters: self.matters.clone(),
            albedo: self.albedo.clone(),
            tx: self.fallen_tx.clone(),
            centre,
            radius,
            speed,
            most: most.min(self.slots.len()),
            afoot,
            settled: self.settled.clone(),
            limits: self.limits(),
        }
    }

    /// Something in the voxels `lo..=hi` may have lost what it lay on
    /// without anything having been dug there - liquid that bore a
    /// thing written afloat has run off: what was written there is
    /// asked how it lies, and what lies on nothing comes down. As a
    /// dig's, the answer is to be had from [`Breaker::fallen`].
    pub fn look_again(&self, lo: [i64; 3], hi: [i64; 3]) {
        let far = (8.0 / VOXEL_M) as i64;
        let afoot = self.edits.begin(lo.map(|v| v - far), hi.map(|v| v + far));
        let mid = [0, 1, 2].map(|a| (lo[a] as f64 + hi[a] as f64 + 1.0) * 0.5 * f64::from(VOXEL_M));
        let job = self.job(DVec3::from(mid), 0.0, 0.0, 0, afoot);
        self.looking.set(self.looking.get() + 1);
        std::thread::spawn(move || {
            let phase = job.phases();
            let cut = voxel_sim::fracture::cut_loose(&job.edits, &phase, job.settled.as_deref(), None, Some((lo, hi)), &job.limits);
            let c = [0, 1, 2].map(|a| (lo[a] as f64 + hi[a] as f64 + 1.0) * 0.5);
            job.fall(cut, c, 0.0);
        });
    }

    /// What digs have done since this was last asked: each dig's own
    /// change (`Change::dug`) and, after it, what it was found to have
    /// cut loose, as a change of its own - or that it cut nothing loose
    /// (`Change::nothing`): every one of them is to be applied. `wait`
    /// for every dig still going, or take what has come.
    ///
    /// A change's pieces are given the slots that are free for their
    /// models, its largest first (a dig's own leave a few for what it
    /// will be found to have cut loose - a lump of the ground left
    /// hanging is to drop as lumps); and of its things come down whole,
    /// as many as there is room for. The rest are not made bodies: the
    /// pieces are among the rubble the change throws up, and a tree
    /// there is no room for is added to that here.
    pub fn fallen(&self, wait: bool) -> Vec<Change> {
        // (what the simulation says floats no longer is looked at)
        if let Some(stranded) = &self.stranded {
            for (lo, hi) in std::mem::take(&mut *stranded.lock().unwrap()) {
                self.look_again(lo, hi);
            }
        }
        let mut out = Vec::new();
        while self.looking.get() > 0 {
            let got = if wait { self.fallen_rx.recv().ok() } else { self.fallen_rx.try_recv().ok() };
            let Some(fallen) = got else { break };
            self.looking.set(self.looking.get() - 1);
            let Some(touched) = fallen.touched else { continue };
            let (lo, hi) = Edited::reach(touched.0, touched.1);
            let mut change = Change {
                lo,
                hi,
                models: Vec::new(),
                bodies: Vec::new(),
                blast: fallen.blast,
                thrown: fallen.thrown,
                wet: fallen.wet,
                dug: fallen.dug,
                wholes: 0,
                told: fallen.told.map(|id| (self.edits.clone(), id)),
                nothing: fallen.nothing,
                gases: fallen.gases,
                slots: Some(self.slots.clone()),
            };
            let room = WHOLES_MOST.saturating_sub(self.slots.wholes());
            for (k, w) in fallen.whole.into_iter().enumerate() {
                if k >= room {
                    change.thrown.extend(w.rubble.into_iter().filter(|t| t.voxels > 0));
                    continue;
                }
                change.wholes += 1;
                change.bodies.push(
                    BodyBundle::new(w.shape, voxel_engine::bodies::PREFAB_BASE + w.prefab, w.pos, Quat::IDENTITY)
                        .with_velocity(w.lin, w.ang)
                        .with_cut(w.cut),
                );
            }
            self.slots.coming(change.wholes);
            // (the more pieces there are about already, the fewer of a
            // blast's are bodies: all of them with none about, a third
            // with every slot in use. Ten blasts in ten seconds had 570
            // pieces in the air at once, and drawing them was a third
            // of a millisecond of every frame.)
            let (free, all) = (self.slots.free(), self.slots.len());
            let share = (1.0 - (all - free) as f32 / 750.0).clamp(0.2, 1.0);
            let most = if fallen.dug.is_some() { free - (free / 3).min(96) } else { free };
            let most = most.min((fallen.pieces.len() as f32 * share).ceil() as usize);
            let slots = self.slots.take(most);
            for ((pos, shape, lin, ang), slot) in fallen.pieces.into_iter().zip(slots) {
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
    pub fn fill(&self, centre: DVec3, radius: f32, material: u8) -> Change {
        let c = (centre / f64::from(VOXEL_M)).to_array();
        let touched = self.edits.edit(|layer| layer.fill_sphere(c, (radius / VOXEL_M) as f64, material));
        let (lo, hi) = Edited::reach(touched.0, touched.1);
        Change {
            lo,
            hi,
            models: Vec::new(),
            bodies: Vec::new(),
            blast: None,
            thrown: Vec::new(),
            wet: Wet::Box(touched.0, touched.1),
            dug: None,
            wholes: 0,
            told: None,
            nothing: false,
            gases: None,
            slots: None,
        }
    }
}

/// How far the things a dig cuts loose are followed, the greatest ball
/// dug so far being of `greatest` voxels' radius.
fn limits(greatest: u32) -> voxel_sim::fracture::Limits {
    voxel_sim::fracture::Limits {
        solid: LOOSE_MOST,
        slight: LOOSE_SLIGHT,
        cells: ISLAND_CELLS,
        deep: (2 * greatest as i64 / 16 + 2).max(voxel_sim::fracture::DEEP),
    }
}

/// A dig, as the thread that does it has it (see [`Breaker::dig`]).
struct DigJob {
    edits: Arc<Edited>,
    matters: Matters,
    albedo: Arc<Vec<[f32; 3]>>,
    tx: std::sync::mpsc::Sender<Fallen>,
    centre: DVec3,
    radius: f32,
    speed: f32,
    most: usize,
    /// (what `Edited::begin` gave for it)
    afoot: u64,
    settled: Option<Arc<voxel_sim::fracture::Settled>>,
    limits: voxel_sim::fracture::Limits,
}

impl DigJob {
    /// What each material is to a body.
    fn phases(&self) -> [Phase; 256] {
        let mut phase = [Phase::Solid; 256];
        for (p, m) in phase.iter_mut().zip(self.matters.0.iter()) {
            *p = m.phase;
        }
        phase
    }

    fn run(self) {
        let began = std::time::Instant::now();
        let centre = self.centre;
        let c = (centre / f64::from(VOXEL_M)).to_array();
        let r = (self.radius / VOXEL_M) as f64;
        let (lo, hi) = (c.map(|v| (v - r).floor() as i64), c.map(|v| (v + r).ceil() as i64));
        let solid = |m: u8| self.matters.0[m as usize].phase == Phase::Solid;
        let within = |p: [i64; 3]| {
            let d = [0, 1, 2].map(|a| p[a] as f64 + 0.5 - c[a]);
            d[0] * d[0] + d[1] * d[1] + d[2] * d[2] <= r * r
        };
        // what is there, piece by piece (and all together: its colour,
        // and how many voxels of it)
        let mut colour = [0f32; 3];
        let mut seen = 0u32;
        let mut pieces: std::collections::HashMap<[i64; 3], Box<[u8; 512]>> = Default::default();
        let (mut mats, mut under) = ([0u8; 64], [0u8; 64]);
        let mut normal = [0f32; 3];
        let (grid0, broken) = if r <= SAMPLED_FROM {
            let b0 = lo.map(|v| v.div_euclid(4) * 4);
            for bz in (b0[2]..=hi[2]).step_by(4) {
                for by in (b0[1]..=hi[1]).step_by(4) {
                    for bx in (b0[0]..=hi[0]).step_by(4) {
                        let mut mask = self.edits.sample_block([bx, by, bz], 1, &mut mats, &mut normal);
                        while mask != 0 {
                            let bit = mask.trailing_zeros() as i64;
                            mask &= mask - 1;
                            let p = [bx + (bit & 3), by + ((bit >> 2) & 3), bz + (bit >> 4)];
                            let m = mats[bit as usize];
                            if !within(p) || !solid(m) {
                                continue;
                            }
                            let k = [0, 1, 2].map(|a| (p[a] - lo[a]).div_euclid(PIECE));
                            let l = [0, 1, 2].map(|a| (p[a] - lo[a]).rem_euclid(PIECE) as usize);
                            pieces.entry(k).or_insert_with(|| Box::new([0; 512]))[l[0] + 8 * (l[1] + 8 * l[2])] = m;
                            let a = self.albedo[m as usize];
                            colour = [colour[0] + a[0], colour[1] + a[1], colour[2] + a[2]];
                            seen += 1;
                        }
                    }
                }
            }
            (lo, seen)
        } else {
            // Too large to go through: pieces are taken from it here and
            // there - of the ground as it is all through, not only its
            // skin (`VoxelSource::buried`) - each a rough lump, and how
            // much there was in all is reckoned from them.
            let grid0 = lo.map(|v| v.div_euclid(PIECE) * PIECE);
            let mut rng = (c[0] as i64 as u64).wrapping_mul(0x9E3779B97F4A7C15) ^ (c[2] as i64 as u64) ^ 0x2545F4914F6CDD1D;
            let mut unit = move || {
                rng ^= rng << 13;
                rng ^= rng >> 7;
                rng ^= rng << 17;
                (rng >> 40) as f64 / (1u64 << 24) as f64
            };
            let want = (self.most.max(8) * 3).min(2048);
            let (mut inside, mut filled) = (0u64, 0u64);
            let mut tries = 0;
            while pieces.len() < want && tries < want * 6 {
                tries += 1;
                let u = [unit() * 2.0 - 1.0, unit() * 2.0 - 1.0, unit() * 2.0 - 1.0];
                if u[0] * u[0] + u[1] * u[1] + u[2] * u[2] > 1.0 {
                    continue;
                }
                let k = [0, 1, 2].map(|a| ((c[a] + u[a] * r).floor() as i64 - grid0[a]).div_euclid(PIECE));
                if pieces.contains_key(&k) {
                    continue;
                }
                let corner = [0, 1, 2].map(|a| grid0[a] + k[a] * PIECE);
                // (a lump: what of the piece is within a ball of its own)
                let (mid, reach) = ([3.0 + 2.0 * unit(), 3.0 + 2.0 * unit(), 3.0 + 2.0 * unit()], 3.2 + 1.6 * unit());
                let squash = [0.8 + 0.5 * unit(), 0.8 + 0.5 * unit(), 0.8 + 0.5 * unit()];
                let mut grid = Box::new([0u8; 512]);
                let mut n = 0;
                for b in 0..8i64 {
                    let o = [corner[0] + 4 * (b & 1), corner[1] + 4 * ((b >> 1) & 1), corner[2] + 4 * (b >> 2)];
                    let mut mask = self.edits.sample_block(o, 1, &mut mats, &mut normal);
                    let mut more = self.edits.buried(o, 1, &mut under) & !mask;
                    mask |= more;
                    while more != 0 {
                        let bit = more.trailing_zeros() as usize;
                        more &= more - 1;
                        mats[bit] = under[bit];
                    }
                    for bit in 0..64i64 {
                        let p = [o[0] + (bit & 3), o[1] + ((bit >> 2) & 3), o[2] + (bit >> 4)];
                        if !within(p) {
                            continue;
                        }
                        inside += 1;
                        let m = mats[bit as usize];
                        if (mask >> bit) & 1 == 0 || !solid(m) {
                            continue;
                        }
                        filled += 1;
                        let a = self.albedo[m as usize];
                        colour = [colour[0] + a[0], colour[1] + a[1], colour[2] + a[2]];
                        seen += 1;
                        let l = [0, 1, 2].map(|a| (p[a] - corner[a]) as usize);
                        let d: f64 = (0..3).map(|a| ((l[a] as f64 + 0.5 - mid[a]) * squash[a]).powi(2)).sum();
                        if d <= reach * reach {
                            grid[l[0] + 8 * (l[1] + 8 * l[2])] = m;
                            n += 1;
                        }
                    }
                }
                if n > 0 {
                    pieces.insert(k, grid);
                }
            }
            let all = 4.0 / 3.0 * std::f64::consts::PI * r * r * r * filled as f64 / inside.max(1) as f64;
            (grid0, all.min(u32::MAX as f64) as u32)
        };
        let touched = self.edits.edit(|layer| layer.fill_sphere(c, r, 0));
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
        pieces.truncate(self.most);
        let (radius, speed) = (self.radius, self.speed);
        let mut fallen = Fallen {
            // (a dig with force behind it - a crater, not a spadeful -
            // throws what lies about it too)
            blast: (speed >= 6.0).then(|| (centre, 3.0 * radius, speed)),
            wet: Wet::Ball(c, r),
            // (its dust and smoke go with its change: `Change::gases`)
            gases: Some((centre, radius)),
            ..Fallen::of(Some(touched))
        };
        if seen > 0 {
            fallen.thrown.push(Thrown {
                at: centre.to_array(),
                radius,
                colour: colour.map(|v| v / seen as f32),
                voxels: broken,
            });
        }
        for (k, grid, _) in pieces {
            let density = |m: u8| self.matters.0[m as usize].density;
            let Some(shape) = VoxelShape::from_fn([8, 8, 8], |x, y, z| grid[(x + 8 * (y + 8 * z)) as usize], density)
                .map(VoxelShape::as_rubble)
            else {
                continue;
            };
            let corner = [0, 1, 2].map(|a| grid0[a] + k[a] * PIECE);
            let pos = DVec3::new(corner[0] as f64, corner[1] as f64, corner[2] as f64) * VOXEL_M as f64 + shape.com.as_dvec3();
            // outward and a little up, each at its own pace and spin
            let h = (k[0] * 73856093 ^ k[1] * 19349663 ^ k[2] * 83492791) as u32;
            let unit = |s: u32| ((h >> s) & 255) as f32 / 255.0;
            // (never downward: what is under the middle is thrown out
            // sideways over the rim, not into the floor of the pit)
            let out = (pos - centre).as_vec3().normalize_or_zero();
            let out = Vec3::new(out.x, out.y.abs() * 0.5 + 0.7, out.z).normalize_or_zero();
            let lin = out * speed * (0.5 + 0.6 * unit(0));
            let ang = Vec3::new(unit(8) - 0.5, unit(16) - 0.5, unit(24) - 0.5) * 6.0;
            fallen.pieces.push((pos, Arc::new(shape), lin, ang));
        }
        fallen.dug = Some(began.elapsed().as_secs_f32() * 1e3);
        let _ = self.tx.send(fallen);
        self.loose(c, r);
    }

    /// What the ball just taken out of the world (middle `c`, radius
    /// `r`, voxels) has cut loose - a tree whose trunk it went through,
    /// a wall, a heap of rubble it undermined: whatever at its rim is
    /// not the ground and no longer reaches any - and what it has left
    /// hanging that is the ground, or stands on such, or was written
    /// there and lies on nothing now: all of it is found and taken out
    /// of the world (voxel-sim, `fracture::cut_loose`), and sent to
    /// come down. (For a tree it is the best part of a tenth of a
    /// second, most of it the following of its leaves.) Nothing of the
    /// world's is held up by having been written there.
    fn loose(self, c: [f64; 3], r: f64) {
        let phase = self.phases();
        let cut = voxel_sim::fracture::cut_loose(&self.edits, &phase, self.settled.as_deref(), Some((c, r)), None, &self.limits);
        // (LV_SAY_LOOSE: what the search found, and what it cost)
        if std::env::var_os("LV_SAY_LOOSE").is_some() {
            log::info!(
                "a dig's rim: {:.0} ms looking for what came loose, {:.0} ms for what hangs, {:.0} ms for what stood on that, {:.0} ms for what was written there and what is adrift ({} blocks of the world read): {} things (each: voxels of ground, of anything else solid, of what is slight; whether it was left hanging; whether it is of a prefab): {:?}",
                cut.ms[0],
                cut.ms[1],
                cut.ms[2],
                cut.ms[3],
                cut.read,
                cut.things.len(),
                cut.things.iter().map(|t| (t.ground, t.solid.len() - t.ground, t.slight.len(), t.hung, t.of.is_some())).collect::<Vec<_>>()
            );
        }
        self.fall(cut, c, r);
    }

    /// Send what a search found loose (`cut`: it is out of the world
    /// already) to come down: what is all that is left of one of the
    /// world's prefabs, whole; the rest in pieces. `c`, `r`: the ball
    /// that was dug (voxels), or the middle of where was looked, and 0.
    fn fall(self, cut: voxel_sim::fracture::Cut, c: [f64; 3], r: f64) {
        let afoot = self.afoot;
        let (edits, matters, tx, albedo, centre) = (self.edits, self.matters, self.tx, self.albedo, self.centre);
        // (the last the simulation hears of this dig)
        let mut fallen = Fallen { told: Some(afoot), ..Fallen::of(None) };
        let loose = cut.things;
        let Some(touched) = cut.touched else {
            // (nothing: said all the same, as a change to the voxel at
            // the middle of the dig, for the simulation to be told with)
            let at = c.map(|v| v.floor() as i64);
            fallen.touched = Some((at, at));
            fallen.nothing = true;
            let _ = tx.send(fallen);
            return;
        };
        let lo0 = [0, 1, 2].map(|a| (c[a] - r).floor() as i64);
        let mut grids: std::collections::HashMap<[i64; 3], Box<[u8; 512]>> = Default::default();
        fallen.touched = Some(touched);
        // (whatever liquid any of it stood in has room to run into now)
        for (a, b) in loose.iter().filter_map(|t| t.wet) {
            fallen.wet = Wet::Box(
                match fallen.wet {
                    Wet::Box(lo, _) => [0, 1, 2].map(|k| lo[k].min(a[k])),
                    _ => a,
                },
                match fallen.wet {
                    Wet::Box(_, hi) => [0, 1, 2].map(|k| hi[k].max(b[k])),
                    _ => b,
                },
            );
        }
        // What is one of the world's prefabs comes down whole; the rest
        // of what came loose, in pieces.
        let prefabs = edits.prefabs();
        let block = edits.instance_block();
        // Of each prefab as it stood, one thing: the most of its trunk
        // that came loose, if that is a length of trunk at all. A ball
        // that grazes a trunk, or goes through a tree near its top,
        // leaves slivers of it besides - a voxel or two of wood with
        // the crown's needles hanging on them - and each of those used
        // to come down as the whole tree over again: the model drawn
        // entire about a body the size of a pebble, tumbling like one,
        // and written into the world as it came to rest - on its head,
        // as like as not. (Of the 83 things twelve blasts brought down
        // whole, some fifty were such.)
        let mut most: std::collections::HashMap<(u32, [i64; 3]), usize> = Default::default();
        for (i, thing) in loose.iter().enumerate() {
            if let Some(of) = thing.of {
                let best = most.entry(of).or_insert(i);
                if thing.solid.len() > loose[*best].solid.len() {
                    *best = i;
                }
            }
        }
        let mut in_pieces = Vec::new();
        for (i, thing) in loose.iter().enumerate() {
            let whole = thing
                .of
                .filter(|of| block > 0 && fallen.whole.len() < WHOLE_MOST && most[of] == i && thing.solid.len() >= WHOLE_LEAST)
                .and_then(|of| whole_of(&prefabs, block, &matters, &albedo, thing, of, centre, c, r));
            match whole {
                Some(w) => {
                    if std::env::var_os("LV_SAY_LOOSE").is_some() {
                        let (lo, hi) = thing.bounds().unwrap_or(([0; 3], [0; 3]));
                        log::info!(
                            "  comes down whole: prefab {} from {:.1},{:.1},{:.1} m, {} solid voxels between {:.1} and {:.1} m up (cut below {:.1} m of its model), left hanging: {}",
                            w.prefab,
                            w.pos.x,
                            w.pos.y,
                            w.pos.z,
                            thing.solid.len(),
                            lo[1] as f32 * VOXEL_M,
                            (hi[1] + 1) as f32 * VOXEL_M,
                            w.cut.below * VOXEL_M,
                            thing.hung
                        );
                    }
                    fallen.whole.push(w)
                }
                None => in_pieces.push(thing),
            }
        }
        // (its rubble: by slices of its height, three metres each)
        let mut slices: std::collections::BTreeMap<i64, ([f64; 3], [f32; 3], u32)> = Default::default();
        // (the pieces that are of what was left hanging: they drop)
        let mut dropped: std::collections::HashSet<[i64; 3]> = Default::default();
        for thing in loose.iter().filter(|t| t.hung) {
            dropped.extend(thing.solid.iter().map(|(p, _)| [0, 1, 2].map(|a| (p[a] - lo0[a]).div_euclid(PIECE))));
        }
        for (p, m) in in_pieces.iter().flat_map(|t| &t.solid) {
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
        // ... and of what hung on them - the needles of a tree's top,
        // gone with a sliver of its trunk, or left with nothing to hang
        // on at all - a puff where they were: one for each stretch of
        // three metres each way that has any number of them.
        let mut puffs: std::collections::BTreeMap<[i64; 3], ([f64; 3], [f32; 3], u32)> = Default::default();
        for thing in &in_pieces {
            let colour = albedo[thing.slight_of as usize];
            for p in &thing.slight {
                let s = puffs.entry(p.map(|v| v.div_euclid(48))).or_insert(([0.0; 3], [0.0; 3], 0));
                *s = (
                    [s.0[0] + p[0] as f64, s.0[1] + p[1] as f64, s.0[2] + p[2] as f64],
                    [s.1[0] + colour[0], s.1[1] + colour[1], s.1[2] + colour[2]],
                    s.2 + 1,
                );
            }
        }
        let mut puffs: Vec<_> = puffs.into_values().filter(|s| s.2 >= 96).collect();
        puffs.sort_unstable_by_key(|s| std::cmp::Reverse(s.2));
        puffs.truncate(16);
        for (sum, colour, n) in puffs {
            fallen.thrown.push(Thrown {
                at: sum.map(|v| (v / n as f64 + 0.5) * VOXEL_M as f64),
                // (bits of it, not lumps: see `throw_rubble`)
                radius: (0.02 * (n as f32).cbrt()).clamp(0.4, 2.5),
                colour: colour.map(|c| c / n as f32),
                voxels: n,
            });
        }
        // (of a wood brought down at once, not every tree's every slice:
        // the most there is room to throw up)
        let mut slices: Vec<_> = slices.into_values().filter(|s| s.2 >= 24).collect();
        slices.sort_unstable_by_key(|s| std::cmp::Reverse(s.2));
        slices.truncate(24);
        for (sum, colour, n) in slices {
            fallen.thrown.push(Thrown {
                at: sum.map(|v| v / n as f64 * VOXEL_M as f64),
                // (a lump of the ground is as wide as it is: a
                // thousand cubes of half a metre, were they bodies)
                radius: (0.03 * (n as f32).cbrt()).clamp(0.5, 2.5),
                colour: colour.map(|c| c / n as f32),
                voxels: n,
            });
        }
        // The largest of its pieces; crumbs are dust. And of a lump of
        // the ground that was left hanging, its top first - of each
        // column of pieces the highest, then the next: there are more
        // of them than can be bodies (a lump of sixty cubic metres is
        // five hundred), and what is seen of a lump is the top of it,
        // grass and all, which is to be seen coming down.
        let mut grids: Vec<([i64; 3], Box<[u8; 512]>, usize)> = grids
            .into_iter()
            .map(|(k, grid)| {
                let n = grid.iter().filter(|&&m| m != 0).count();
                (k, grid, n)
            })
            .filter(|p| p.2 >= 6)
            .collect();
        let tops: std::collections::HashMap<[i64; 2], i64> = grids.iter().fold(Default::default(), |mut tops, p| {
            let top = tops.entry([p.0[0], p.0[2]]).or_insert(i64::MIN);
            *top = (*top).max(p.0[1]);
            tops
        });
        grids.sort_unstable_by_key(|p| {
            let under = if dropped.contains(&p.0) { tops[&[p.0[0], p.0[2]]] - p.0[1] } else { 0 };
            (under, std::cmp::Reverse(p.2), p.0)
        });
        grids.truncate(LOOSE_PIECES);
        // What came loose is not thrown: it goes over, away from the
        // cut - each piece the faster the higher above the cut it
        // was, as the top of a falling tree goes faster than its
        // foot - and comes apart as it goes.
        for (k, grid, _) in grids {
            let density = |m: u8| matters.0[m as usize].density;
            let Some(shape) = VoxelShape::from_fn([8, 8, 8], |x, y, z| grid[(x + 8 * (y + 8 * z)) as usize], density)
                .map(VoxelShape::as_rubble)
            else {
                continue;
            };
            let corner = [0, 1, 2].map(|a| lo0[a] + k[a] * PIECE);
            let pos = DVec3::new(corner[0] as f64, corner[1] as f64, corner[2] as f64) * VOXEL_M as f64 + shape.com.as_dvec3();
            let h = (k[0] * 73856093 ^ k[1] * 19349663 ^ k[2] * 83492791) as u32;
            let unit = |s: u32| ((h >> s) & 255) as f32 / 255.0;
            // (away from the middle of the dig, each piece for itself: of
            // a ring of trees about a crater every one goes outward)
            let away = Vec3::new((pos.x - centre.x) as f32, 0.0, (pos.z - centre.z) as f32);
            let away = if away.length() > 0.05 { away.normalize() } else { Vec3::X };
            let up = ((pos.y - centre.y) as f32).max(0.0);
            // (... but what was left hanging goes nowhere but down)
            let over = if dropped.contains(&k) { 0.0 } else { 1.0 };
            let lin = away * (0.45 * up).min(6.0) * over + Vec3::new(unit(0) - 0.5, 0.0, unit(8) - 0.5) * 0.4;
            let ang = Vec3::new(away.z, 0.0, -away.x) * 0.6 * over + Vec3::new(unit(8) - 0.5, unit(16) - 0.5, unit(24) - 0.5);
            fallen.pieces.push((pos, Arc::new(shape), lin, ang));
        }
        let _ = tx.send(fallen);
    }
}

/// How high the highest solid voxel of the prefab `prefab` is, voxels
/// from its corner (found once for each, from the top down).
fn model_top(prefabs: &[Arc<dyn voxel_engine::source::Prefab>], prefab: u32, block: i64, matters: &Matters) -> i64 {
    static TOPS: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<u32, i64>>> = std::sync::OnceLock::new();
    let tops = TOPS.get_or_init(Default::default);
    if let Some(&top) = tops.lock().unwrap().get(&prefab) {
        return top;
    }
    let Some(model) = prefabs.get(prefab as usize) else { return 0 };
    let dims = model.dims().map(|d| d as i64 * block);
    let (mut mats, mut normal) = ([0u8; 64], [0f32; 3]);
    let mut top = 0;
    'down: for by in (0..dims[1] / 4).rev() {
        let mut high = -1;
        for bz in 0..dims[2] / 4 {
            for bx in 0..dims[0] / 4 {
                let mut mask = model.sample_block([bx * 4, by * 4, bz * 4], 1, &mut mats, &mut normal);
                while mask != 0 {
                    let bit = mask.trailing_zeros() as i64;
                    mask &= mask - 1;
                    if matters.0[mats[bit as usize] as usize].phase == Phase::Solid {
                        high = high.max(by * 4 + ((bit >> 2) & 3));
                    }
                }
            }
        }
        if high >= 0 {
            top = high;
            break 'down;
        }
    }
    tops.lock().unwrap().insert(prefab, top);
    top
}

/// `thing`, which a dig (middle `c`, radius `r`, voxels; `centre`,
/// metres) has cut loose and which is what is left of one of the
/// world's prefabs (`stood`: which, and where: `fracture::Loose::of`),
/// as a body of its own.
#[allow(clippy::too_many_arguments)]
fn whole_of(
    prefabs: &[Arc<dyn voxel_engine::source::Prefab>],
    block: i64,
    matters: &Matters,
    albedo: &[[f32; 3]],
    thing: &voxel_sim::fracture::Loose,
    stood: (u32, [i64; 3]),
    centre: DVec3,
    c: [f64; 3],
    r: f64,
) -> Option<Whole> {
    let n = thing.solid.len();
    let (prefab, corner) = stood;
    let dims = prefabs.get(prefab as usize)?.dims().map(|d| d as i64 * block);
    // felt in cells of several voxels: a cell is there if enough of it is
    let gd = dims.map(|d| (d / WHOLE_CELL) as u32);
    let mut cells = vec![(0u8, 0u8); (gd[0] * gd[1] * gd[2]) as usize];
    let (mut outside, mut lowest, mut foot) = (0usize, i64::MAX, [0i64; 3]);
    let mut own: Vec<([i32; 3], u8)> = Vec::with_capacity(n);
    let (mut sum, mut colour) = ([0f64; 3], [0f32; 3]);
    for &(p, m) in &thing.solid {
        let l = [0, 1, 2].map(|a| p[a] - corner[a]);
        if (0..3).any(|a| l[a] < 0 || l[a] >= dims[a]) {
            outside += 1;
            continue;
        }
        own.push((l.map(|v| v as i32), m));
        if l[1] < lowest {
            (lowest, foot) = (l[1], l);
        }
        let g = l.map(|v| (v / WHOLE_CELL) as u32);
        let cell = &mut cells[(g[0] + gd[0] * (g[1] + gd[1] * g[2])) as usize];
        *cell = (cell.0.saturating_add(1), m);
        sum = [sum[0] + p[0] as f64, sum[1] + p[1] as f64, sum[2] + p[2] as f64];
        let a = albedo[m as usize];
        colour = [colour[0] + a[0], colour[1] + a[1], colour[2] + a[2]];
    }
    if outside * 20 > n {
        return None;
    }
    // It is drawn, and written when it lies, as its whole model but for
    // the ball that cut it and what is under the cut (`Cut`): so it has
    // to be all of its model that is over the cut. A tree an earlier
    // blast took the top of, or the stump one left, is not - it would
    // come down with its top grown again - and comes down in pieces.
    let highest = own.iter().map(|v| v.0[1] as i64).max()?;
    if highest + 24 < model_top(prefabs, prefab, block, matters) {
        return None;
    }
    let enough = (WHOLE_CELL * WHOLE_CELL * WHOLE_CELL / 10) as u8;
    let shape = VoxelShape::of_cells(
        gd,
        WHOLE_CELL as f32 * VOXEL_M,
        |x, y, z| {
            let (count, m) = cells[(x + gd[0] * (y + gd[1] * z)) as usize];
            if count >= enough { m } else { 0 }
        },
        |m| matters.0[m as usize].density,
    )?;
    // It touches the world with voxels of its own: of every three
    // quarters of a metre of its height, the furthest out eight ways
    // round - a few dozen to a hundred and fifty to a tree, each a ball
    // of half a voxel that looks at the 27 voxels round it, where the
    // cells of its surface were as many balls and more of two voxels,
    // looking at 343 each. Of its trunk (`VoxelShape::trunk_of`), not
    // of its boughs: it lies on its trunk, crown and all, and its
    // boughs, which it has not got to lie on, keep it from rolling as a
    // pole - as if it were held a quarter of its width out.
    let keel = 0.25 * dims[0].min(dims[2]) as f32 * VOXEL_M;
    let shape = shape.as_felled(&VoxelShape::points_along(&VoxelShape::trunk_of(&own), 1, 12), keel);
    let corner_m = DVec3::new(corner[0] as f64, corner[1] as f64, corner[2] as f64) * VOXEL_M as f64;
    let pos = corner_m + shape.com.as_dvec3();
    // It goes over away from the dig, about its foot: slowly to begin
    // with - its weight does the rest. (So does what was left hanging
    // with the ground it stood on, as it goes down with that: let
    // straight down, it landed on its foot and stood there.)
    let foot_m = corner_m + DVec3::new(foot[0] as f64 + 0.5, foot[1] as f64, foot[2] as f64 + 0.5) * VOXEL_M as f64;
    let away = Vec3::new((pos.x - centre.x) as f32, 0.0, (pos.z - centre.z) as f32);
    let away = if away.length() > 0.05 { away.normalize() } else { Vec3::X };
    let ang = Vec3::Y.cross(away) * 0.35;
    let lin = ang.cross((pos - foot_m).as_vec3());
    let own_n = own.len().max(1);
    let (lo, hi) = thing.bounds()?;
    Some(Whole {
        prefab,
        pos,
        shape: Arc::new(shape),
        cut: voxel_sim::physics::Cut {
            ball: [
                (c[0] - corner[0] as f64) as f32,
                (c[1] - corner[1] as f64) as f32,
                (c[2] - corner[2] as f64) as f32,
                r as f32,
            ],
            below: lowest as f32,
        },
        lin,
        ang,
        rubble: [
            Thrown {
                at: sum.map(|v| (v / own_n as f64 + 0.5) * VOXEL_M as f64),
                radius: 1.5,
                colour: colour.map(|c| c / own_n as f32),
                voxels: own_n as u32,
            },
            Thrown {
                at: [0, 1, 2].map(|a| (lo[a] as f64 + hi[a] as f64 + 1.0) * 0.5 * VOXEL_M as f64),
                radius: 2.5,
                colour: albedo[thing.slight_of as usize],
                voxels: thing.slight.len() as u32,
            },
        ],
    })
}

/// See [`Live::cloth`].
pub fn hang_cloth(world: &mut World, lib: &BodyLibrary, at: DVec3, toward: Vec3) {
    let toward = Vec3::new(toward.x, 0.0, toward.z).normalize_or(Vec3::X);
    let across = Vec3::new(toward.z, 0.0, -toward.x);
    let corner = at - across.as_dvec3();
    if let Some(cloth) = lib.cloth("cloth", corner, across, toward, (8, 12), |_, j| j == 0) {
        world.spawn((cloth,));
    }
}

/// See [`Live::lump`].
pub fn drop_lump(world: &mut World, lib: &BodyLibrary, at: DVec3) {
    if let Some(lump) = lib.lump("jelly", at - DVec3::splat(0.5), [4, 4, 4]) {
        world.spawn((lump,));
    }
}

/// A bridge of planks from `from` to `to` (metres; laid level, at the
/// height of `to`): each plank held to the next at both its ends, the
/// first and the last to the world. It bears what is put on it, sways,
/// and gives way where it has to hold more than it can. Returns how many
/// planks it is of.
pub fn lay_bridge(world: &mut World, lib: &BodyLibrary, from: DVec3, to: DVec3) -> usize {
    use voxel_sim::joints::{Joint, JointKind};
    use voxel_sim::physics::Pose;
    let Some(&model) = lib.by_name.get("plank") else { return 0 };
    let dims = lib.models[model as usize].dims;
    // (a plank lies across the bridge: its length is the bridge's width,
    // its width a step along it)
    let (wide, step) = (dims[0] as f32 * VOXEL_M, dims[2] as f32 * VOXEL_M + 0.06);
    let from = DVec3::new(from.x, to.y, from.z);
    let displacement = (to - from).as_vec3();
    let span = displacement.length();
    let along = displacement.normalize_or(Vec3::X);
    let across = Vec3::new(along.z, 0.0, -along.x);
    // It hangs in a curve, a twelfth of its span deep at the middle:
    // laid straight from end to end it would be drawn as taut as a wire
    // by its own weight (the tighter a bridge is hung the harder it
    // pulls on its ends), and gave way at once.
    let sag = span / 12.0;
    let curve = |t: f32| along * (t * span) - Vec3::Y * (4.0 * sag * t * (1.0 - t));
    // (places along it, evenly spaced by the length of the curve)
    let pieces = 256;
    let mut run = vec![0.0f32; pieces + 1];
    for k in 1..=pieces {
        run[k] = run[k - 1] + (curve(k as f32 / pieces as f32) - curve((k - 1) as f32 / pieces as f32)).length();
    }
    let n = ((run[pieces] / step).round() as usize).clamp(2, 60);
    let place = |i: usize| {
        let want = run[pieces] * i as f32 / n as f32;
        let k = run.partition_point(|&r| r < want).clamp(1, pieces);
        let f = (want - run[k - 1]) / (run[k] - run[k - 1]).max(1e-6);
        curve((k as f32 - 1.0 + f) / pieces as f32)
    };
    let mut last: Option<(voxel_sim::ecs::Entity, Pose)> = None;
    for i in 0..n {
        let (p0, p1) = (place(i), place(i + 1));
        let dir = (p1 - p0).normalize_or(along);
        // (the plank's own x across the bridge, its z along it)
        let rot = Quat::from_mat3(&glam::Mat3::from_cols(across, dir.cross(across), dir));
        let at = from + ((p0 + p1) * 0.5).as_dvec3();
        let Some(body) = lib.body("plank", at, rot) else { return i };
        let pose = Pose { pos: at, rot };
        let e = world.spawn(body);
        // held at both ends of its near edge - to the plank before it,
        // or (the first) to the world - and the last at its far edge too
        let mut hold = |end: Vec3, other: Option<(voxel_sim::ecs::Entity, Pose)>| {
            for side in [-1.0f32, 1.0] {
                let on = from + (end + across * (side * (0.5 * wide - 0.1))).as_dvec3();
                let joint = Joint::new(JointKind::Ball, (e, &pose), on, other.as_ref().map(|(e, p)| (*e, p)), on, Vec3::Y)
                    .breaking_at(150_000.0);
                world.spawn((joint,));
            }
        };
        hold(p0, last);
        if i + 1 == n {
            hold(p1, None);
        }
        last = Some((e, pose));
    }
    n
}

/// The library's models, as the renderer takes them.
pub fn models(library: &BodyLibrary) -> Vec<([u32; 3], &[u8])> {
    library.models.iter().map(|m| (m.dims, &m.mats[..])).collect()
}

/// Is a body moving more than a crawl (by its last step)?
fn moving(b: &voxel_sim::runner::BodyPose, dt: f32) -> bool {
    let dt = dt.max(1e-4);
    let lin = (b.cur.pos - b.prev.pos).length() as f32 / dt;
    let ang = b.cur.rot.angle_between(b.prev.rot) / dt;
    lin > 1.0 || ang > 0.5
}

/// Which bodies are left undrawn (diagnostic: LV_NO_TREE_DRAW leaves the
/// world's prefabs that are bodies undrawn, LV_NO_PIECE_DRAW everything
/// else). Whoever lists bodies every frame asks once and keeps the
/// answer: the environment used to be asked once a body a frame, some
/// hundreds of times a frame with a blast's pieces about.
#[derive(Clone, Copy, Debug, Default)]
pub struct Undrawn {
    pub wholes: bool,
    pub pieces: bool,
}

impl Undrawn {
    /// As the environment says.
    pub fn asked() -> Self {
        Self {
            wholes: std::env::var_os("LV_NO_TREE_DRAW").is_some(),
            pieces: std::env::var_os("LV_NO_PIECE_DRAW").is_some(),
        }
    }
}

/// What to draw of a step, seen from `cam` (metres): each body `alpha`
/// of the way from its last pose to this one.
pub fn instances(snap: &Snapshot, alpha: f32, models: &[Arc<VoxelShape>], cam: DVec3, undrawn: Undrawn, out: &mut Vec<BodyInstance>) {
    out.clear();
    for b in &snap.bodies {
        // (a model of the library's or of the run-time's, or one of the
        // world's prefabs)
        if b.model < voxel_engine::bodies::PREFAB_BASE && models.get(b.model as usize).is_none() {
            continue;
        }
        // (diagnostic: see `Undrawn`)
        let whole = b.model >= voxel_engine::bodies::PREFAB_BASE;
        if if whole { undrawn.wholes } else { undrawn.pieces } {
            continue;
        }
        let pose = b.at(alpha);
        let rel = (pose.pos - cam).as_vec3();
        // (too far to be a pixel: not drawn)
        if rel.length() > 4000.0 * b.radius {
            continue;
        }
        out.push(BodyInstance {
            pos: rel.to_array(),
            model: b.model as f32,
            rot: pose.rot.to_array(),
            com: b.com.to_array(),
            slot: (b.id as usize % voxel_engine::bodies::MAX_BODIES) as f32,
            cut: b.cut.ball,
            below: b.cut.below,
            // (one of the world's prefabs that is moving - a tree coming
            // down - is drawn in cells of four voxels while it does)
            spare: [
                // (it is moving: drawn more coarsely while it does)
                (!b.asleep && moving(b, snap.dt)) as u32 as f32,
                // (liquid stands by it: some of it may be seen through water)
                b.wet as u32 as f32,
                0.0,
            ],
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

/// What the test viewer's keys do to the simulation a [`Live`] holds,
/// each by way of whoever steps it (`Live::act`); nothing, where it holds
/// none. (They are the test scene's, and are kept with it. The rest of
/// what `SceneSim`, the simulation running beside the viewer, did - its
/// thread, a frame's lists, the boxes that settled, a change handed over
/// - is `Live`'s, which does it for a run without a window too.)
impl Live {
    /// What a look from `from` along `dir` meets within `reach` metres
    /// ([`Breaker::look`]).
    pub fn look(&self, from: DVec3, dir: Vec3, reach: f32) -> Option<(DVec3, DVec3)> {
        self.breaker()?.look(from, dir, reach)
    }

    /// A spring at `at`: `m3_s` cubic metres of water a second from now on.
    pub fn spring(&mut self, at: DVec3, m3_s: f32) {
        self.act(move |world| spring(world, at, m3_s));
    }

    /// A ball of water `radius` metres let go at `at` ([`pour`]).
    pub fn pour(&mut self, at: DVec3, radius: f32) {
        self.act(move |world| {
            match pour(world, at, radius) {
                Ok(m3) => log::info!("poured {m3:.1} m3 at {:.1},{:.1},{:.1}", at.x, at.y, at.z),
                Err(error) => log::warn!("{error}"),
            }
        });
    }

    /// Let `cubic_m` of the gas `name` out at `at`, within `radius_m`, as
    /// hot as `heat` (see `voxel_sim::gas::emit`).
    pub fn puff(&mut self, name: String, at: DVec3, cubic_m: f32, radius_m: f32, heat: f32) {
        self.act(move |world| {
            let kind = world.has_resource::<GasKinds>().then(|| world.resource::<GasKinds>().named(&name)).flatten();
            if let Some(kind) = kind {
                voxel_sim::gas::emit(world, kind, at, cubic_m, radius_m, heat);
            }
        });
    }

    /// Throw a body from `from` along `dir`: of the `nth` kind there is,
    /// counted round (the next kind each time, for whoever counts its
    /// throws). Returns the kind's name.
    pub fn throw(&mut self, nth: usize, from: DVec3, dir: Vec3) -> String {
        let Some(library) = self.library() else { return String::new() };
        let mut names: Vec<String> = library.by_name.keys().cloned().collect();
        names.sort();
        let Some(name) = names.get(nth % names.len().max(1)).cloned() else { return String::new() };
        let (lib, kind) = (library.clone(), name.clone());
        let (at, vel) = (from + dir.as_dvec3() * 1.5, dir * 9.0);
        let spin = Vec3::new(1.1, 0.4, -0.8);
        self.act(move |world: &mut World| {
            if let Some(body) = lib.body(&kind, at, Quat::IDENTITY) {
                world.spawn(body.with_velocity(vel, spin));
            }
        });
        name
    }

    /// `n` bodies of every kind there is, let fall over `at` ([`drop_heap`]).
    pub fn heap(&mut self, n: u32, at: DVec3) {
        self.act(move |world: &mut World| drop_heap(world, n, at));
    }

    /// A cloth two metres wide and three long, held by one edge on a
    /// rail at `at` (metres) that runs across the way `toward` (level),
    /// and let go lying out level toward it: it swings down and hangs.
    pub fn cloth(&mut self, at: DVec3, toward: Vec3) {
        let Some(lib) = self.library().cloned() else { return };
        self.act(move |world: &mut World| hang_cloth(world, &lib, at, toward));
    }

    /// A lump of jelly a metre each way, let fall from `at` (metres).
    pub fn lump(&mut self, at: DVec3) {
        let Some(lib) = self.library().cloned() else { return };
        self.act(move |world: &mut World| drop_lump(world, &lib, at));
    }

    /// A bridge of planks from `from` to `to` ([`lay_bridge`]).
    pub fn bridge(&mut self, from: DVec3, to: DVec3) {
        let Some(lib) = self.library().cloned() else { return };
        self.act(move |world: &mut World| {
            lay_bridge(world, &lib, from, to);
        });
    }

    /// Take every body out of the world.
    pub fn clear_bodies(&mut self) {
        self.act(|world: &mut World| {
            let all = world.read::<voxel_sim::physics::RigidBody>().entities().to_vec();
            for e in all {
                world.despawn(e);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel_scene::{Overrides, Project, Registry};

    #[test]
    fn tools_can_target_one_voxel_at_distant_signed_positions() {
        let project = Project::find(std::path::Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
        let scene = Scene::read(&project.scene("yard"), &Registry::core(), &Overrides::default()).unwrap();
        let Simulated { mut sim, breaker, .. } = simulation(&scene).unwrap();
        let edits = scene.voxels().unwrap();
        let voxel_m = f64::from(VOXEL_M);
        for metres in [-2_000_000, -204_800, 204_800, 2_000_000] {
            let cell = [metres * 16 + 1, 80 * 16, -metres * 16 + 1];
            let centre = DVec3::from_array(cell.map(|i| (i as f64 + 0.5) * voxel_m));
            let neighbour = [cell[0] + 1, cell[1], cell[2]];
            breaker.fill(centre, VOXEL_M * 0.4, 1).apply(&mut sim.world);
            assert_eq!((edits.voxel(cell), edits.voxel(neighbour)), (1, 0));
            // The diagonal crosses the corner for less than two millimetres.
            let low = centre - DVec3::splat(voxel_m * 0.5);
            let from = low + DVec3::new(-1.2, 0.5, -0.21) * voxel_m;
            let (grazed, _) = breaker.look(from, Vec3::new(1.0, 0.0, 1.0), 1.0).unwrap();
            assert_eq!((grazed / voxel_m).floor().as_i64vec3().to_array(), cell);
            let (hit, before) = breaker.look(centre + DVec3::Y, -Vec3::Y, 2.0).unwrap();
            assert_eq!((hit / voxel_m).floor().as_i64vec3().to_array(), cell);
            assert!(before.y >= centre.y + voxel_m * 0.5);
            assert!(breaker.look(centre + DVec3::new(voxel_m, 1.0, 0.0), -Vec3::Y, 2.0).is_none());
            breaker.dig(hit, VOXEL_M * 0.4, 0.0, 0);
            for change in breaker.fallen(true) {
                change.apply(&mut sim.world);
            }
            assert_eq!(edits.voxel(cell), 0);
        }
    }

    /// A dig in a scene whose simulation names neither gases nor anything
    /// soft - the yard: the ground is taken out, the pieces come down and
    /// are ground again. (A change woke the soft things near it without
    /// asking whether the simulation knew of any: the first dig in such a
    /// scene stopped the program.)
    #[test]
    fn a_dig_in_a_scene_that_names_nothing_soft() {
        let project = Project::find(std::path::Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
        let scene = Scene::read(&project.scene("yard"), &Registry::core(), &Overrides::default()).unwrap();
        assert_eq!(scene.sim_parts(), ["physics", "rubble", "liquids", "sheets"]);
        let Simulated { mut sim, library, settled, breaker, .. } = simulation(&scene).unwrap();
        assert_eq!(library.models.len(), 1);
        let body_ids = |world: &World| {
            let ids = world.read::<voxel_scene::Id>();
            let mut bodies: Vec<_> = world.read::<RigidBody>().entities().iter().map(|&e| ids.get(e).copied()).collect();
            bodies.sort_unstable();
            bodies
        };
        let authored = body_ids(&sim.world);
        assert!(authored.iter().all(Option::is_some));
        let edits = scene.voxels().unwrap();
        // (the turf's top is at 32 m: the voxel under it, and one a metre down)
        let (top, under) = ([8080, 511, 8080], [8080, 496, 8080]);
        assert_eq!((edits.voxel(top), edits.voxel([8080, 512, 8080])), (1, 0));
        breaker.dig(DVec3::new(505.0, 32.0, 505.0), 1.5, 6.0, 96);
        let mut pieces = 0;
        for change in breaker.fallen(true) {
            pieces += change.models.len();
            change.apply(&mut sim.world);
        }
        assert!(pieces > 0, "nothing broke off");
        assert_eq!((edits.voxel(top), edits.voxel(under)), (0, 0));
        // ten seconds on: every piece lies still and is ground again
        for _ in 0..600 {
            for change in breaker.fallen(false) {
                change.apply(&mut sim.world);
            }
            sim.step();
        }
        assert_eq!(body_ids(&sim.world), authored);
        assert_eq!(sim.world.resource::<voxel_sim::rubble::Census>().written[0] as usize, pieces);
        assert!(!settled.lock().unwrap().is_empty());
    }
}
