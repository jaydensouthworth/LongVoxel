//! One frame, for the window and for a run without one; and the one way
//! a change to the world's voxels is told to whoever has to hear of it.
//!
//! `viewer.rs` and `main.rs` each wrote this for themselves: the camera
//! said to the streamer and what it has ready taken, the simulation
//! stepped or its last step asked for, its bodies, gases and sheets of
//! liquid listed for the renderer, and what it has changed of the world,
//! and what digs have broken off it, handed on - to the streamer, which
//! builds that part of the tree again, to the renderer, whose picture of
//! it is out of date, and to the simulation. A [`Live`] does it for both,
//! and holds what it is done with: the streamer, and the scene's
//! simulation if it runs one.
//!
//! The two did not write it alike in everything. What each did is kept
//! as it did it, and every difference is a thing said here and not the
//! way two files happened to be written: where the simulation is stepped
//! ([`Run`]), how far a frame takes one that is stepped here ([`Pace`]),
//! and what each caller says of the streamer and of its picture
//! ([`Options`]).
//!
//! (It is `voxel-runtime`'s, when there is such a crate.)

mod play;
pub(crate) use play::EditState;

use crate::scene_sim::{self, Breaker, Change, Simulated, Undrawn};
use anyhow::Result;
use glam::{DVec3, Vec3};
use std::sync::Arc;
use voxel_engine::bodies::BodyInstance;
use voxel_engine::gas::GasPuff;
use voxel_engine::gpu_world::UPLOAD_SEGMENT;
use voxel_engine::headless::HeadlessRenderer;
use voxel_engine::renderer::TraceRenderer;
use voxel_engine::sheet::SheetTile;
use voxel_engine::stream::{Packet, Streamer};
use voxel_engine::types::Camera;
use voxel_sim::app::Sim;
use voxel_sim::data::BodyLibrary;
use voxel_sim::ecs::World;
use voxel_sim::physics::PhysStats;
use voxel_sim::runner::{SimHandle, SnapshotOut};
use voxel_sim::shape::VoxelShape;

mod preview;
pub(crate) use preview::Preview;

/// What draws the world, as far as a frame here has to do with it: it is
/// asked what its rays met too coarse and where the frame is seen from,
/// and told where the content of the voxels has changed. (The window's
/// renderer; and the one a run without a window has, which is that one
/// with what is drawn over a frame about it.)
pub trait Picture {
    /// See [`TraceRenderer::take_seen`].
    fn take_seen(&mut self, out: &mut Vec<[u32; 2]>) -> [[i64; 3]; 2];
    /// See [`TraceRenderer::note_changed_box`].
    fn note_changed_box(&mut self, lo: [i64; 3], hi: [i64; 3]);
    /// See [`TraceRenderer::eye`].
    fn eye(&self, camera: &Camera, packets: &[Packet]) -> DVec3;
}

impl Picture for TraceRenderer {
    fn take_seen(&mut self, out: &mut Vec<[u32; 2]>) -> [[i64; 3]; 2] {
        TraceRenderer::take_seen(self, out)
    }
    fn note_changed_box(&mut self, lo: [i64; 3], hi: [i64; 3]) {
        TraceRenderer::note_changed_box(self, lo, hi)
    }
    fn eye(&self, camera: &Camera, packets: &[Packet]) -> DVec3 {
        TraceRenderer::eye(self, camera, packets)
    }
}

impl Picture for HeadlessRenderer {
    fn take_seen(&mut self, out: &mut Vec<[u32; 2]>) -> [[i64; 3]; 2] {
        self.inner.take_seen(out)
    }
    fn note_changed_box(&mut self, lo: [i64; 3], hi: [i64; 3]) {
        HeadlessRenderer::note_changed_box(self, lo, hi)
    }
    fn eye(&self, camera: &Camera, packets: &[Packet]) -> DVec3 {
        self.inner.eye(camera, packets)
    }
}

/// What whoever makes the frames says of the streamer and of its picture.
#[derive(Clone, Copy)]
pub struct Options {
    /// Keep the detail centred on the camera. (Off, `--no-stream`: the
    /// tree stays as it was built, but for what is changed in it - that
    /// is built again all the same.)
    pub streaming: bool,
    /// Tell the streamer what the renderer's rays met that was too
    /// coarse. (A run without a window leaves it out with LV_NO_SEEN, a
    /// diagnostic. The viewer has never read that switch.)
    pub seen: bool,
    /// Where the simulation has changed the world - rubble come to rest -
    /// leave the picture's history alone: the streamer is told, and the
    /// renderer is not. (The viewer's experiment, LV_QUIET_SETTLE. A run
    /// without a window has never read that switch.)
    pub quiet_settle: bool,
}

/// Where a scene's simulation is stepped. The two frames there were did
/// four things differently, and each goes with this:
///
/// - *The order of a frame.* Stepped here, the simulation comes first -
///   digs, the step, what it changed - and then the streamer is told
///   where the camera is and its writes are taken. Beside a simulation
///   on its own thread the streamer comes first. (Neither order is
///   needed by anything read here: the streamer builds on its own
///   thread, and what it is asked in a frame is never ready in the same
///   one. Each is kept so that neither path's frames move.) The lists
///   of what is drawn are made last in both: they are laid from the
///   eye the frame is drawn from, and that goes with where the trees'
///   windows stand once the frame's writes are in ([`Picture::eye`]).
/// - *Digs.* What a dig has done comes back from its thread some frames
///   on. Stepped here, a frame that steps waits for every dig that is
///   afoot before it does: a run without a window is to be the same
///   every time, and what a dig cuts loose comes down some tenths of a
///   second sooner there than it does for someone playing. Beside a
///   simulation on its own thread a frame takes what has come, and never
///   waits.
/// - *The eye.* The gases are shown about the eye, and the simulation is
///   told where it is: before every step where it is stepped here, and
///   where it is on its own thread - each telling a message to that
///   thread - when the eye has moved more than a metre.
/// - *What is shown.* Stepped here, the bodies are where the last step
///   left them, and the gases as far past it as the frame's caller says
///   ([`Pace::Here`]). On its own thread, both are as far between the
///   last two steps as the clock says at that moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Run {
    /// By whoever makes the frames, a step a frame at most: a run
    /// without a window.
    Here,
    /// On a thread of its own, by the clock: the viewer.
    Apart,
}

/// How far a frame takes the simulation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pace {
    /// It is not this frame's to say: the simulation goes by the clock,
    /// on its own thread ([`Run::Apart`]), or there is none. (One that
    /// is stepped here stands still for such a frame.)
    Clock,
    /// Of a simulation stepped here ([`Run::Here`]; one on its own
    /// thread does not read it). `step`: a step now, before the frame is
    /// drawn. `on`: how far past its last step the gases are shown, in
    /// steps - a run that steps every few frames only draws them between
    /// their last two states, as a viewer does.
    Here { step: bool, on: f32 },
}

/// Who changed the voxels: which is who has still to hear of it. The
/// streamer always has, and so has the renderer, if one is named.
pub enum Who {
    /// The simulation itself - rubble come to rest, liquid that has run.
    /// It is not told what it did.
    Simulation,
    /// A dig, or something built (`Breaker::fallen`, `Breaker::fill`).
    /// The simulation is told all of it at once - the world there to be
    /// asked about afresh, what lay near woken, the pieces that broke
    /// off put in: `Change::apply`.
    Breaker(Change),
    /// A direct edit, including a brush stroke in an editor.
    Hand,
    /// A procedural change confined to the detailed source.
    Detail,
}

/// A scene's simulation, as a [`Live`] holds it.
struct Held {
    run: Stepped,
    mirror: voxel_scene::mirror::Mirror,
    /// The kinds of body there are to spawn, and their models.
    library: BodyLibrary,
    breaker: Breaker,
    /// The boxes of the world the simulation changes, as it changes
    /// them (see [`Simulated::settled`]).
    settled: voxel_scene::Changed,
    /// Every model bodies are drawn from: the library's, then those of
    /// what has broken off the world (by slot).
    models: Vec<Arc<VoxelShape>>,
    /// Where the eye was when a simulation on its own thread was last
    /// told (metres of the world).
    eye: DVec3,
}

enum Stepped {
    Here(Sim),
    Apart(SimHandle),
}

/// What a frame is made with, between its camera and its renderer.
pub struct Live {
    pub animation: crate::animation::AnimatedDraw,
    walking: Option<(voxel_sim::voxels::WorldVoxels, f64)>,
    // (the streamer first: it is the first to go)
    streamer: Streamer,
    options: Options,
    /// Last requested pixel angle and, during a resize drag, when to
    /// replan. Each newly installed streamer starts with a fresh request.
    generation_request: Option<(f64, Option<std::time::Instant>)>,
    /// (the cells the renderer's rays met too coarse, on their way to
    /// the streamer)
    seen: Vec<[u32; 2]>,
    seen_turn: u32,
    sim: Option<Held>,
    /// (diagnostics, asked of the environment once: see [`Undrawn`], and
    /// LV_NO_GAS_DRAW, which leaves the gases undrawn - to tell what
    /// drawing them costs)
    undrawn: Undrawn,
    no_gases: bool,
    /// The simulation's bodies as the last frame shows them (see
    /// `scene_sim::instances`); none, with no simulation.
    pub bodies: Vec<BodyInstance>,
    editing: bool,
    editor_frame: Option<(Arc<voxel_sim::runner::Snapshot>, f32)>,
    /// ... its puffs of gas ...
    pub gases: Vec<GasPuff>,
    /// ... and the tiles of liquid lying in sheets.
    pub sheets: Vec<SheetTile>,
    /// What the step that frame shows cost, and what it stepped.
    pub stats: PhysStats,
}

/// Coalesce authored changes whose corners occupy the same 64 m cell.
pub(crate) fn placement_regions(
    boxes: Vec<voxel_engine::place::VoxelBox>,
    camera_m: [f64; 3],
) -> Vec<voxel_engine::place::VoxelBox> {
    use std::collections::BTreeMap;
    use voxel_engine::place::VoxelBox;
    if boxes.len() < 2 {
        return boxes;
    }
    let cell = (64.0 / voxel_engine::VOXEL_SIZE_M) as i64;
    let mut bins: BTreeMap<[i64; 3], VoxelBox> = BTreeMap::new();
    for b in boxes {
        bins.entry(b.lo.map(|v| v.div_euclid(cell)))
            .and_modify(|total| {
                for a in 0..3 {
                    total.lo[a] = total.lo[a].min(b.lo[a]);
                    total.hi[a] = total.hi[a].max(b.hi[a]);
                }
            })
            .or_insert(b);
    }
    let eye = camera_m.map(|v| v / voxel_engine::VOXEL_SIZE_M as f64);
    let distance = |b: &VoxelBox| {
        (0..3).map(|a| (eye[a] - eye[a].clamp(b.lo[a] as f64, b.hi[a] as f64)).powi(2)).sum::<f64>()
    };
    let mut regions: Vec<_> = bins.into_values().collect();
    regions.sort_by_cached_key(|b| distance(b).to_bits());
    regions
}

pub(crate) fn queue_placements(stream: &Streamer, boxes: Vec<voxel_engine::place::VoxelBox>, camera_m: [f64; 3]) {
    for b in placement_regions(boxes, camera_m) {
        stream.rebuild_world(b.lo, b.hi);
    }
}

impl Live {
    pub fn new(streamer: Streamer, options: Options) -> Self {
        Self {
            animation: Default::default(),
            walking: None,
            streamer,
            options,
            generation_request: None,
            seen: Vec::new(),
            seen_turn: 0,
            sim: None,
            undrawn: Undrawn::asked(),
            no_gases: std::env::var_os("LV_NO_GAS_DRAW").is_some(),
            bodies: Vec::new(),
            editing: false,
            editor_frame: None,
            gases: Vec::new(),
            sheets: Vec::new(),
            stats: PhysStats::default(),
        }
    }

    /// The scene's simulation ([`scene_sim::simulation`]), to run beside
    /// the frames from now on, where `run` says; with the sun and the
    /// wind its gases are under (`scene_sim::set_sky`: set before
    /// anything else is done to a simulation stepped here, and the first
    /// thing sent to one on its own thread - as each caller did it).
    pub fn simulate(&mut self, of: Simulated, run: Run, sun: Vec3, wind: Vec3) {
        let Simulated { mut sim, library, settled, breaker, mirror } = of;
        let models = library.models.clone();
        let run = match run {
            Run::Here => {
                scene_sim::set_sky(&mut sim.world, sun, wind);
                Stepped::Here(sim)
            }
            Run::Apart => {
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
                let handle = if self.editing { SimHandle::spawn_paused(sim) } else { SimHandle::spawn(sim) };
                handle.send(move |world| scene_sim::set_sky(world, sun, wind));
                Stepped::Apart(handle)
            }
        };
        self.sim = Some(Held { mirror, run, library, breaker, settled, models, eye: DVec3::splat(f64::MAX) });
    }

    pub fn walking(&mut self) -> Option<(&mut voxel_sim::voxels::WorldVoxels, f64)> {
        self.walking.as_mut().map(|(world, gravity)| (world, *gravity))
    }

    pub fn enable_walking(&mut self, scene: &voxel_scene::Scene, eye: DVec3, max_step_m: f64) -> anyhow::Result<voxel_sim::character::Character> {
        let (mut world, gravity) = scene.character_world()?;
        anyhow::ensure!(gravity.is_finite() && gravity <= 0., "walking requires downward or zero gravity");
        // Walking queries a local neighbourhood while the player travels.
        // Limit its private cache to 1024 one-metre chunks.
        world.capacity = 1024;
        let mut character = voxel_sim::character::Character::from_eye(eye);
        character.max_step_m = max_step_m;
        let support = voxel_sim::character::sweep_box(&mut world, character.centre_m, character.half_m,
            -DVec3::Y * f64::from(voxel_sim::VOXEL_M))?;
        anyhow::ensure!(!support.is_some_and(|h| h.inside), "the player would begin inside solid voxels");
        character.grounded = support.is_some_and(|h| h.fraction == 0. && h.normal[1] > 0);
        self.walking = Some((world, gravity));
        Ok(character)
    }

    pub fn disable_walking(&mut self) { self.walking = None; }

    pub fn placements_changed<R: Picture>(&mut self, boxes: Vec<voxel_engine::place::VoxelBox>, camera_m: [f64; 3], renderer: &mut R) {
        for b in placement_regions(boxes, camera_m) {
            self.changed(b.lo, b.hi, Who::Hand, Some(renderer));
        }
    }

    /// The streamer, to ask (how much room the camera has, whether it
    /// has caught up, what it has done). What is changed in the world is
    /// not said to it here but to [`Live::changed`]. (One test makes its
    /// frames itself, and says the camera to it and takes its writes by
    /// hand: `--sheet-truth`.)
    pub fn streamer(&self) -> &Streamer {
        &self.streamer
    }

    pub fn options(&self) -> Options { self.options }

    pub fn fit_detail(&mut self, angle: f64, now: std::time::Instant) {
        if !self.options.streaming { return; }
        // Apply a newly opened window or scene immediately. Repeated
        // compositor configures resize the image immediately too, but
        // should not each trigger a speculative pass over both trees.
        match self.generation_request {
            Some((previous, _)) if previous != angle => {
                self.generation_request = Some((angle, Some(now + std::time::Duration::from_millis(64))));
                return;
            }
            Some((_, None)) => return,
            Some((_, Some(deadline))) if now < deadline => return,
            _ => {}
        }
        self.streamer.set_generation_angle(angle);
        self.generation_request = Some((angle, None));
    }

    /// Is there a simulation?
    pub fn simulated(&self) -> bool {
        self.sim.is_some()
    }

    /// What digs, builds and breaks in the simulation's world.
    pub fn breaker(&self) -> Option<&Breaker> {
        self.sim.as_ref().map(|held| &held.breaker)
    }

    /// Freeze the ordinary viewport at its current simulated state while inspecting it.
    pub fn edit_mode(&mut self, on: bool) {
        self.animation.set_paused(on);
        self.editing = on;
        self.editor_frame = None;
        if let Some(Held {
            run: Stepped::Apart(handle),
            ..
        }) = &self.sim
        {
            handle.set_paused(on);
        }
    }

    /// Apply authored changes to the existing simulation, including while paused.
    pub fn sync_scene(&mut self, scene: &voxel_scene::Scene) -> anyhow::Result<()> {
        self.animation.sync_roots(scene);
        if let Some((old, _)) = &self.walking {
            let (mut world, gravity) = scene.character_world()?;
            world.capacity = old.capacity;
            self.walking = Some((world, gravity));
        }
        let Some(held) = &mut self.sim else { return Ok(()); };
        let commands = held.mirror.sync(scene)?;
        if commands.is_empty() { return Ok(()); }
        let apply = move |world: &mut World| {
            for command in commands { command.apply(world); }
        };
        match &mut held.run {
            Stepped::Here(sim) => {
                apply(&mut sim.world);
                sim.extract();
                self.editor_frame = None;
            }
            Stepped::Apart(handle) => handle.send(apply),
        }
        Ok(())
    }

    /// The paused snapshot used for picking. A new publication can change grip occlusion.
    pub(crate) fn editor_snapshot_id(&self) -> usize {
        self.editor_frame.as_ref().map_or(0, |(frame, _)| Arc::as_ptr(frame) as usize)
    }

    pub fn editor_body_frame(&self) -> Option<(&Arc<voxel_sim::runner::Snapshot>, f32)> {
        self.editor_frame.as_ref().map(|(snapshot, alpha)| (snapshot, *alpha))
    }

    pub fn pick_editor_body(
        &self,
        from: DVec3,
        dir: DVec3,
        reach: f64,
    ) -> Option<(
        voxel_sim::runner::BodyHit,
        voxel_scene::Bounds,
        voxel_scene::WorldTransform,
    )> {
        let (frame, alpha) = self.editor_frame.as_ref()?;
        let models = &self.sim.as_ref()?.models;
        let hit = frame.pick_body(models, from, dir, reach, *alpha)?;
        let (bounds, transform) = self.editor_body(hit.body)?;
        Some((hit, bounds, transform))
    }

    /// Read just the selected body for a Play inspector sample. Do not hold
    /// another snapshot between frames or copy the simulation world.
    pub(crate) fn runtime_body_center(&self, id: voxel_scene::Id) -> Option<[f64; 3]> {
        let center = |s: &voxel_sim::runner::Snapshot, alpha: f32| {
            s.bodies
                .iter()
                .find(|b| b.scene == id.0)
                .map(|b| b.at(alpha).pos.to_array())
        };
        if let Some((frame, alpha)) = self.editor_body_frame() {
            return center(frame, alpha);
        }
        match &self.sim.as_ref()?.run {
            Stepped::Here(sim) => center(&sim.world.resource::<SnapshotOut>().0, 1.),
            Stepped::Apart(handle) => {
                let frame = handle.snapshot();
                center(&frame, frame.alpha(std::time::Instant::now()))
            }
        }
    }

    /// Resolve an authored body selected by scene ID against the frozen edit snapshot.
    pub fn editor_authored_body(&self, id: voxel_scene::Id) -> Option<(u32, voxel_scene::Bounds, voxel_scene::WorldTransform)> {
        let (frame, _) = self.editor_frame.as_ref()?;
        let body = frame.bodies.iter().find(|b| b.scene == id.0)?;
        let (bounds, pose) = self.editor_body(body.id)?;
        Some((body.id, bounds, pose))
    }

    /// World bounds and transform from the same frozen snapshot drawn on screen.
    pub fn editor_body(&self, id: u32) -> Option<(voxel_scene::Bounds, voxel_scene::WorldTransform)> {
        self.editor_body_at(id, &mut None)
    }

    pub fn editor_body_at(&self, id: u32, index: &mut Option<usize>) -> Option<(voxel_scene::Bounds, voxel_scene::WorldTransform)> {
        let (frame, alpha) = self.editor_frame.as_ref()?;
        if !index.is_some_and(|i| frame.bodies.get(i).is_some_and(|body| body.id == id)) {
            *index = frame.bodies.iter().position(|body| body.id == id);
        }
        let body = frame.bodies.get((*index)?)?;
        let model = self.sim.as_ref()?.models.get(body.model as usize)?;
        let pose = body.at(*alpha);
        let size = DVec3::from_array(model.dims.map(f64::from)) * f64::from(model.cell);
        let (mut lo, mut hi) = (DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY));
        for n in 0..8 {
            let corner = DVec3::from_array(std::array::from_fn(|a| {
                if n & (1 << a) == 0 {
                    0.
                } else {
                    size[a]
                }
            }));
            let p = pose.pos + pose.rot.as_dquat() * (corner - body.com.as_dvec3());
            lo = lo.min(p);
            hi = hi.max(p);
        }
        Some((
            voxel_scene::Bounds {
                lo: lo.to_array(),
                hi: hi.to_array(),
            },
            voxel_scene::WorldTransform {
                at: pose.pos.to_array(),
                rot: pose.rot,
                scale: 1.,
            },
        ))
    }

    /// The kinds of body the simulation has to spawn.
    pub fn library(&self) -> Option<&BodyLibrary> {
        self.sim.as_ref().map(|held| &held.library)
    }

    pub fn render_models(&self) -> Vec<([u32; 3], &[u8])> {
        let mut models = self.library().map(crate::scene_sim::models).unwrap_or_default();
        models.extend(self.animation.actors.models());
        models
    }

    /// Reserve space for already spawned dynamic models when an imported
    /// grid also appears on a rig. Static animation grids precede those slots.
    pub fn check_model_replacement(&self, name: &str, size: [u32; 3]) -> Result<()> {
        let actors = &self.animation.actors;
        if !actors.model_sizes().any(|(key, _)| name == key) { return Ok(()); }
        let bodies = self.library().into_iter().flat_map(|lib| lib.models.iter().map(|m| m.dims));
        let rigs = actors.model_sizes().map(|(key, dims)| if key == name { size } else { dims });
        let dynamic = self.sim.as_ref().map_or(0, |held| held.models.len() - held.library.models.len());
        voxel_engine::bodies::check_model_sizes(bodies.chain(rigs), dynamic)
    }

    pub fn refresh_actors(
        &mut self,
        scene: &voxel_scene::Scene,
        renderer: Option<(&voxel_engine::gpu::Gpu, &mut voxel_engine::bodies::BodyRenderer)>,
    ) -> Result<()> {
        let actors = scene.preview_animations()?;
        if let Some((gpu, bodies)) = renderer {
            let mut models = self.library().map(crate::scene_sim::models).unwrap_or_default();
            models.extend(actors.models());
            let dynamic = self.broken_off();
            voxel_engine::bodies::check_model_sizes(models.iter().map(|m| m.0), dynamic.len())?;
            // The model buffer is shared by both frames in flight. This
            // sync is confined to replacing geometry, never a pose update.
            unsafe { gpu.device.device_wait_idle()?; }
            bodies.set_models(&models)?;
            for (slot, shape) in dynamic { bodies.set_dynamic(slot, shape.dims, &shape.mats)?; }
        }
        self.animation.replace_actors(actors);
        Ok(())
    }

    pub fn render_bodies(&mut self, camera:DVec3, seconds:f64) -> anyhow::Result<&[voxel_engine::bodies::BodyInstance]> {
        let count = self.library().map_or(0, |lib| lib.models.len());
        self.animation.bodies(&self.bodies, count, camera, seconds)
    }

    pub fn render_preview(
        &mut self, camera: DVec3, seconds: f64, preview: voxel_scene::animation::ClipPreview<'_>,
    ) -> anyhow::Result<&[voxel_engine::bodies::BodyInstance]> {
        let count = self.library().map_or(0, |lib| lib.models.len());
        self.animation.bodies_with_preview(&self.bodies, count, camera, seconds, Some(preview))
    }

    /// The simulation, if it is stepped here: to be read.
    pub fn sim(&self) -> Option<&Sim> {
        match self.sim.as_ref().map(|held| &held.run) {
            Some(Stepped::Here(sim)) => Some(sim),
            _ => None,
        }
    }

    /// The simulation, if it is stepped here, with its breaker and its
    /// kinds of body: for whoever sets things up in it by hand before
    /// the frames begin.
    pub fn here(&mut self) -> Option<(&mut Sim, &Breaker, &BodyLibrary)> {
        match &mut self.sim {
            Some(Held { run: Stepped::Here(sim), breaker, library, .. }) => Some((sim, breaker, library)),
            _ => None,
        }
    }

    /// Have `job` done to the simulation's world: at once, if it is
    /// stepped here; before its next step, if it is on its own thread.
    /// (Nothing, with no simulation.)
    pub fn act(&mut self, job: impl FnOnce(&mut World) + Send + 'static) {
        match self.sim.as_mut().map(|held| &mut held.run) {
            Some(Stepped::Here(sim)) => job(&mut sim.world),
            Some(Stepped::Apart(handle)) => handle.send(job),
            None => {}
        }
    }

    /// The models of what has broken off so far (slot, shape): what a
    /// body renderer made anew has to be given again.
    pub fn broken_off(&self) -> Vec<(usize, Arc<VoxelShape>)> {
        let Some(held) = &self.sim else { return Vec::new() };
        let first = held.library.models.len();
        held.models.iter().enumerate().skip(first).map(|(i, m)| (i - first, m.clone())).collect()
    }

    /// One frame's worth of it, for the camera at `camera`: the
    /// streamer told and its writes taken (they are returned: to be
    /// applied, in order, before the frame is traced), the simulation
    /// stepped if `pace` says so, or its last step asked for, its lists
    /// made ([`Live::bodies`], `gases`, `sheets`, `stats`) and what has
    /// changed in the world handed on ([`Live::changed`]). In which
    /// order, and what else goes with where the simulation is stepped:
    /// [`Run`].
    ///
    /// `landed` is called with each change a dig has made that shows,
    /// before it is handed on: it is the caller's to give the models of
    /// the pieces to what draws bodies (`Change::models`), to throw up
    /// the rubble (`Change::thrown`), and to say what it likes of it.
    pub fn frame<R: Picture>(
        &mut self,
        camera: &Camera,
        pace: Pace,
        renderer: &mut R,
        landed: &mut dyn FnMut(&Change, &mut R) -> Result<()>,
    ) -> Result<Vec<Packet>> {
        match self.sim.as_ref().map(|held| &held.run) {
            None => Ok(self.stream(camera, renderer)),
            Some(Stepped::Here(_)) => {
                let (step, on) = match pace {
                    Pace::Here { step, on } => (step, on),
                    Pace::Clock => (false, 1.0),
                };
                if step && !self.editing {
                    // What digs have done, and what the simulation says
                    // has lost the liquid that bore it (waited for: a
                    // run without a window is to be the same every time
                    // - what a dig cuts loose comes down some tenths of
                    // a second sooner here than it does for someone
                    // playing).
                    self.land(true, renderer, landed)?;
                    if let Some(Held { run: Stepped::Here(sim), .. }) = &mut self.sim {
                        // (the gases are shown about the eye)
                        let eye = camera.pos.to_array().map(|c| c / voxel_sim::VOXEL_M as f64);
                        sim.world.insert_resource(voxel_sim::gas::GasEye(Some(eye)));
                    }
                    self.step(renderer);
                } else {
                    self.settled(renderer);
                }
                let writes = self.stream(camera, renderer);
                self.lists(renderer.eye(camera, &writes), on);
                Ok(writes)
            }
            Some(Stepped::Apart(_)) => {
                let writes = self.stream(camera, renderer);
                // ... and the simulation's bodies, where they are at this
                // moment
                self.lists(renderer.eye(camera, &writes), 0.0);
                if let Some(Held { run: Stepped::Apart(handle), eye, .. }) = &mut self.sim {
                    // (the gases are shown about the eye: said when it has moved)
                    let cam = camera.pos;
                    if cam.distance(*eye) > 1.0 {
                        *eye = cam;
                        let at = cam.to_array().map(|c| c / voxel_sim::VOXEL_M as f64);
                        handle.send(move |world| world.insert_resource(voxel_sim::gas::GasEye(Some(at))));
                    }
                }
                self.settled(renderer);
                // (what a dig has been found to have cut loose - a tree
                // gone through at the trunk - leaves the world and comes
                // down)
                self.land(false, renderer, landed)?;
                Ok(writes)
            }
        }
    }

    /// The streamer's part of a frame. LOD follows the camera; whatever
    /// the streamer has ready is copied in at the top of the frame.
    fn stream<R: Picture>(&mut self, camera: &Camera, renderer: &mut R) -> Vec<Packet> {
        if self.options.streaming {
            self.streamer.set_camera(camera.pos.to_array());
            let f = camera.basis().z_axis;
            self.streamer.set_view([f.x as f64, f.y as f64, f.z as f64]);
            // what the rays met that was too coarse (every fourth
            // frame's: the streamer makes a pass thirty times a second)
            self.seen_turn = self.seen_turn.wrapping_add(1);
            if self.options.seen && self.seen_turn % 4 == 0 {
                // (cells of the trees as the frame that met them drew
                // them: said with the corners it drew them at)
                let drawn_at = renderer.take_seen(&mut self.seen);
                self.streamer.set_seen(&self.seen, drawn_at);
            }
        }
        self.streamer.drain_some(UPLOAD_SEGMENT as usize / 2)
    }

    /// What the frame shows of the simulation: its bodies seen from
    /// `cam` (the eye the frame is drawn from, metres of the world), its
    /// gases, its sheets, and what its last step cost. `on`: see
    /// [`Pace::Here`].
    fn lists(&mut self, cam: DVec3, on: f32) {
        let Some(held) = &self.sim else { return };
        // (the step that is shown, how far between its two poses each
        // body is, and how far past it the gases are)
        let taken;
        let local;
        let (snap, alpha, on) = match &held.run {
            Stepped::Here(sim) => {
                local = sim.world.resource::<SnapshotOut>();
                let snap = &local.0;
                if self.editing && self.editor_frame.is_none() {
                    self.editor_frame = Some((Arc::new(snap.clone()), 1.));
                }
                (snap, 1.0, on)
            }
            Stepped::Apart(handle) => {
                taken = handle.snapshot();
                let alpha = taken.alpha(std::time::Instant::now());
                if self.editing {
                    self.editor_frame = Some((Arc::clone(&taken), alpha));
                }
                (&*taken, alpha, alpha)
            }
        };
        scene_sim::instances(snap, alpha, &held.models, cam, self.undrawn, &mut self.bodies);
        if !self.no_gases {
            self.gases = scene_sim::puffs(snap, on);
        }
        self.sheets = scene_sim::sheet_tiles(snap);
        self.stats = snap.stats;
    }

    /// One step of a simulation that is stepped here, and what it
    /// changed of the world handed on: what a frame that steps does,
    /// and what a run does by itself to let things come to rest before
    /// its first frame. (A simulation on its own thread steps itself:
    /// of that one, only what it has changed is handed on.)
    pub fn step<R: Picture>(&mut self, renderer: &mut R) {
        if let Some(Held { run: Stepped::Here(sim), .. }) = &mut self.sim {
            sim.step();
        }
        self.settled(renderer);
    }

    /// The boxes of the world the simulation has changed since this was
    /// last asked (rubble that came to rest is world again: draw it so).
    fn settled<R: Picture>(&mut self, renderer: &mut R) {
        let Some(held) = &self.sim else { return };
        let boxes = std::mem::take(&mut *held.settled.lock().unwrap());
        for (lo, hi) in boxes {
            // (experiment: LV_QUIET_SETTLE leaves the picture's history
            // alone where rubble has settled - `Options::quiet_settle`)
            let renderer = if self.options.quiet_settle { None } else { Some(&mut *renderer) };
            self.changed(lo, hi, Who::Simulation, renderer);
        }
    }

    /// What digs have done since this was last asked (`Breaker::fallen`:
    /// each dig's own change and, after it, what it was found to have
    /// cut loose), handed on. `wait` for every dig still going, or take
    /// what has come. `landed`: see [`Live::frame`].
    pub fn land<R: Picture>(
        &mut self,
        wait: bool,
        renderer: &mut R,
        landed: &mut dyn FnMut(&Change, &mut R) -> Result<()>,
    ) -> Result<()> {
        let Some(held) = &self.sim else { return Ok(()) };
        for change in held.breaker.fallen(wait) {
            // (a dig that cut nothing loose: for the simulation alone)
            if change.nothing() {
                self.tell(change);
                continue;
            }
            landed(&change, renderer)?;
            self.changed(change.lo, change.hi, Who::Breaker(change), Some(&mut *renderer));
        }
        Ok(())
    }

    /// The content of the voxels `lo..=hi` (the detailed tree's) is
    /// other than it was, and `who` made it so. Everyone who has to hear
    /// of it hears of it here, and nowhere else: the streamer, which
    /// builds what the tree holds of them again; the renderer, if one is
    /// named, whose picture of them is of what was there (it is left out
    /// where the picture is to be left alone); and the simulation, if it
    /// was not the simulation's own doing.
    pub fn changed<R: Picture>(&mut self, lo: [i64; 3], hi: [i64; 3], who: Who, renderer: Option<&mut R>) {
        if let Some((world, _)) = &mut self.walking { world.forget(lo, hi); }
        if matches!(who, Who::Detail) {
            self.streamer.rebuild(0, lo, hi);
        } else {
            self.streamer.rebuild_world(lo, hi);
        }
        if let Some(renderer) = renderer {
            renderer.note_changed_box(lo, hi);
        }
        match who {
            Who::Simulation => {}
            Who::Breaker(change) => {
                // (the models of its pieces: a body the simulation makes
                // of one names it by its slot, and is drawn once the
                // model is known here)
                if let Some(held) = &mut self.sim {
                    for (slot, shape) in &change.models {
                        let index = held.library.models.len() + slot;
                        if held.models.len() <= index {
                            held.models.resize(index + 1, shape.clone());
                        }
                        held.models[index] = shape.clone();
                    }
                }
                self.tell(change);
            }
            Who::Hand | Who::Detail => {
                let edit = voxel_sim::voxels::VoxelsChanged { lo, hi };
                self.act(move |world| edit.apply(world));
            }
        }
    }

    /// The simulation's part of a change: applied at once where it is
    /// stepped here, sent to its thread where it is not.
    fn tell(&mut self, change: Change) {
        match self.sim.as_mut().map(|held| &mut held.run) {
            Some(Stepped::Here(sim)) => change.apply(&mut sim.world),
            Some(Stepped::Apart(handle)) => handle.send(move |world: &mut World| change.apply(world)),
            None => {}
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::atomic::Ordering::Relaxed;
    use voxel_engine::source::VoxelSource;
    use voxel_engine::stream::{StreamInit, TreeDesc};
    use voxel_engine::world::{build_world, BuildParams};
    use voxel_scene::{Overrides, Project, Registry, Scene};

    /// What a test has for a renderer: it keeps what it is told.
    #[derive(Default)]
    pub(crate) struct Told {
        noted: Vec<([i64; 3], [i64; 3])>,
        asked: usize,
    }

    impl Picture for Told {
        fn take_seen(&mut self, out: &mut Vec<[u32; 2]>) -> [[i64; 3]; 2] {
            out.clear();
            self.asked += 1;
            [[0; 3]; 2]
        }
        fn eye(&self, camera: &Camera, _: &[Packet]) -> DVec3 {
            camera.pos
        }
        fn note_changed_box(&mut self, lo: [i64; 3], hi: [i64; 3]) {
            self.noted.push((lo, hi));
        }
    }

    /// The yard, and a `Live` with a streamer over its tree - built here,
    /// coarsely, with no GPU and nothing of the cache.
    pub(crate) fn yard(quiet_settle: bool) -> (Scene, Live, Camera) {
        let project = Project::find(std::path::Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
        let mut scene = Scene::read(&project.scene("yard"), &Registry::core(), &Overrides::default()).unwrap();
        // These fixtures measure just the bodies made by the dig.
        for name in ["crate.spring", "crate", "pond.spring"] {
            scene.apply(voxel_scene::Change::SetOff { target: voxel_scene::Target::Entity(voxel_scene::IdText(name.into())), off: true }).unwrap();
        }
        let live = for_scene(&scene, quiet_settle);
        let camera = Camera { pos: glam::DVec3::from(scene.anchor()), yaw: 0.5, pitch: -0.1, fov_y: 1.0 };
        (scene, live, camera)
    }

    pub(crate) fn for_scene(scene: &Scene, quiet_settle: bool) -> Live {
        let (depth, voxel_m) = (scene.frame().depth, scene.frame().voxel_m);
        let at = scene.anchor();
        let gen_angle = 0.004;
        let source: Arc<dyn VoxelSource + Send + Sync> = scene.streaming_voxels().unwrap();
        let world = build_world(
            source.as_ref(),
            &BuildParams { depth, anchor_vox: at.map(|m| m / voxel_m), gen_angle, prefabs: None },
            scene.materials(),
        );
        let normals: Vec<u16> = bytemuck::cast_slice(&world.normals_packed).to_vec();
        let streamer = Streamer::new(StreamInit {
            normals,
            mats_used: world.material_count as u32,
            node_cap: world.nodes.len() as u32 * 2 + (1 << 20),
            mat_cap: world.material_count as u32 * 2 + (16 << 20),
            trees: vec![TreeDesc {
                root: 0,
                depth,
                source,
                corner: [0; 3],
                units_per_m: 1.0 / voxel_m,
                offset: [0.0; 3],
                prefabs: world.prefabs.clone(),
            }],
            nodes: world.nodes,
            registry: scene.materials().clone(),
            gen_angle,
            built_for: at,
            hysteresis: None,
        });
        Live::new(streamer, Options { streaming: true, seen: true, quiet_settle })
    }

    /// Frames that step the simulation themselves, as a run without a
    /// window makes them, and a dig beside them: its change is waited
    /// for and comes with the first frame; the models of its pieces are
    /// known, and the pieces drawn; they come to rest and are ground
    /// again; and of the dig and of each thing that settled the streamer
    /// and the renderer are told - the renderer not of what settled,
    /// where that is to be left alone.
    #[test]
    fn a_dig_beside_frames_that_step() {
        for quiet in [false, true] {
            let (scene, mut live, camera) = yard(quiet);
            live.simulate(scene_sim::simulation(&scene).unwrap(), Run::Here, Vec3::Y, Vec3::ZERO);
            let mut picture = Told::default();
            // (of each change that landed: on which frame, the slots of
            // its pieces' models, and whether it was the dig's own)
            let mut landed: Vec<(u32, Vec<usize>, bool)> = Vec::new();
            live.breaker().unwrap().dig(DVec3::new(505.0, 32.0, 505.0), 1.5, 6.0, 96);
            let (mut most, mut settled_by) = (0, None);
            // ten seconds of them
            for frame in 0..600u32 {
                live.frame(&camera, Pace::Here { step: true, on: 0.0 }, &mut picture, &mut |change, _| {
                    landed.push((frame, change.models.iter().map(|m| m.0).collect(), change.dug.is_some()));
                    Ok(())
                })
                .unwrap();
                most = most.max(live.bodies.len());
                if most > 0 && live.bodies.is_empty() && settled_by.is_none() {
                    settled_by = Some(frame);
                }
            }
            assert!(!landed.is_empty() && landed[0].0 == 0 && landed[0].2, "the dig's own change was not waited for: {landed:?}");
            let pieces: Vec<usize> = landed.iter().flat_map(|l| l.1.iter().copied()).collect();
            assert!(!pieces.is_empty(), "nothing broke off");
            let known: Vec<usize> = live.broken_off().iter().map(|m| m.0).collect();
            assert!(pieces.iter().all(|slot| known.contains(slot)), "a piece's model is not known: {pieces:?} of {known:?}");
            assert!(most > 0, "no piece was drawn as a body");
            assert!(settled_by.is_some() && live.stats.bodies == 0, "the pieces are bodies yet: {:?}", live.stats);
            // (the renderer hears of each change a dig made; and of each
            // box that settled, unless that is to be left alone)
            if quiet {
                assert_eq!(picture.noted.len(), landed.len());
            } else {
                assert!(picture.noted.len() > landed.len(), "nothing that settled was said to the renderer");
            }
            // ... and the streamer was told, and has built it again
            let began = std::time::Instant::now();
            while live.streamer().stats().rebuilt.load(Relaxed) == 0 && began.elapsed().as_secs() < 20 {
                live.frame(&camera, Pace::Here { step: false, on: 1.0 }, &mut picture, &mut |_, _| Ok(())).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            assert!(live.streamer().stats().rebuilt.load(Relaxed) > 0, "the streamer built nothing again");
            // (what the rays met is asked for every fourth frame)
            assert!(picture.asked >= 150);
        }
    }

    #[test]
    fn editor_picks_the_body_at_its_rendered_pose_and_freezes_it() {
        let (mut scene, mut live, camera) = yard(true);
        scene
            .apply(voxel_scene::Change::SetOff {
                target: voxel_scene::Target::Entity(voxel_scene::IdText("crate".into())),
                off: false,
            })
            .unwrap();
        live.simulate(
            scene_sim::simulation(&scene).unwrap(),
            Run::Here,
            Vec3::Y,
            Vec3::ZERO,
        );
        let mut picture = Told::default();
        let stepping = || Pace::Here {
            step: true,
            on: 1.0,
        };
        live.frame(&camera, stepping(), &mut picture, &mut |_, _| Ok(()))
            .unwrap();
        live.edit_mode(true);
        let from = DVec3::new(510., 34., 505.);
        let mut first = None;
        for _ in 0..3 {
            live.frame(&camera, stepping(), &mut picture, &mut |_, _| Ok(()))
                .unwrap();
            let (hit, bounds, transform) = live.pick_editor_body(from, DVec3::Z, 20.).unwrap();
            assert_eq!(hit.scene, scene.id("crate"));
            assert!(bounds.lo[2] <= from.z + hit.distance + 1e-6);
            assert!(bounds.hi[2] > from.z + hit.distance);
            assert!(scene
                .pick_world(from.to_array(), DVec3::Z.to_array(), hit.distance)
                .unwrap()
                .is_none());
            if let Some(before) = first {
                assert_eq!(transform, before);
            }
            first = Some(transform);
        }
        let below = [510., 31., 510.];
        let (hit, _, _) = live
            .pick_editor_body(DVec3::from(below), DVec3::Y, 20.)
            .unwrap();
        let blocker = scene
            .pick_world(below, DVec3::Y.to_array(), hit.distance)
            .unwrap()
            .unwrap();
        assert!(blocker.0 < hit.distance && blocker.1.is_none());
        live.edit_mode(false);
        assert!(live.pick_editor_body(from, DVec3::Z, 20.).is_none());
    }

    #[test]
    fn authored_body_moves_update_the_paused_frame_without_a_physics_step() {
        let (mut scene, mut live, camera) = yard(false);
        scene.apply(voxel_scene::Change::SetOff {
            target: voxel_scene::Target::Entity(voxel_scene::IdText("crate".into())),
            off: false,
        }).unwrap();
        for run in [Run::Here, Run::Apart] {
            live.simulate(scene_sim::simulation(&scene).unwrap(), run, Vec3::Y, Vec3::ZERO);
            live.edit_mode(true);
            let mut picture = Told::default();
            let origin = DVec3::new(510., 34., 510.);
            let scene_id = scene.id("crate").unwrap().0;
            let mut wait_for = |live: &mut Live, at: DVec3| {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                loop {
                    live.frame(&camera, Pace::Clock, &mut picture, &mut |_, _| Ok(())).unwrap();
                    let (snap, _) = live.editor_frame.as_ref().unwrap();
                    if let Some(b) = snap.bodies.iter().find(|b| b.scene == scene_id && b.at(1.).pos.abs_diff_eq(at, 1e-6)) {
                        let (bounds, pose) = live.editor_body(b.id).unwrap();
                        assert_eq!(pose.at, at.to_array());
                        assert!(bounds.lo[1] < at.y && bounds.hi[1] > at.y);
                        return (b.id, snap.step);
                    }
                    assert!(std::time::Instant::now() < deadline, "{run:?} never displayed {at:?}");
                    std::thread::yield_now();
                }
            };
            let moved = origin + DVec3::X * scene.frame().voxel_m;
            let undo = scene.apply(voxel_scene::Change::Set {
                target: voxel_scene::Target::Entity(voxel_scene::IdText("crate".into())),
                kind: "Transform".into(), field: "at".into(),
                value: Some(voxel_scene::file::raw_of(&moved.to_array()).unwrap()),
            }).unwrap();
            assert!(scene.drain().contains(&voxel_scene::Cost::Sim));
            live.sync_scene(&scene).unwrap();
            let moved_body = wait_for(&mut live, moved);
            scene.apply(undo).unwrap();
            live.sync_scene(&scene).unwrap();
            assert_eq!(wait_for(&mut live, origin), moved_body);
            live.edit_mode(false);
        }
    }

    #[test]
    fn walking_reads_authored_and_play_edits_and_forgets_their_cached_solid_cells() {
        use voxel_scene::SimMode;
        let (mut scene, mut live, _) = yard(false);
        let p = [8080, 540, 8080];
        let eye = DVec3::new(505., 48., 505.);
        live.enable_walking(&scene, eye, voxel_sim::character::Character::DEFAULT_STEP_M).unwrap();
        let solid = |live: &mut Live| live.walking().unwrap().0.any_solid(p, p);
        assert!(!solid(&mut live));
        scene.edit_layer("built").unwrap().edit(|e| e.set(p, 2));
        live.changed(p, p, Who::Hand, None::<&mut Told>);
        assert!(solid(&mut live));
        scene.session(SimMode::Stepped).unwrap();
        scene.voxels().unwrap().edit(|e| e.set(p, 0));
        live.changed(p, p, Who::Simulation, None::<&mut Told>);
        assert!(!solid(&mut live));
        scene.stop().unwrap();
        live.changed(p, p, Who::Hand, None::<&mut Told>);
        assert!(solid(&mut live));
        live.disable_walking();
        assert!(live.walking().is_none());
    }

    #[test]
    fn a_hand_edit_invalidates_the_running_simulations_collision_cache() {
        let (scene, mut live, _) = yard(false);
        live.simulate(scene_sim::simulation(&scene).unwrap(), Run::Here, Vec3::Y, Vec3::ZERO);
        let p = [8080, 540, 8080];
        let material = || live.sim().unwrap().world.resource_mut::<voxel_sim::voxels::WorldVoxels>().at(p).1;
        assert_eq!(material(), 0);
        scene.voxels().unwrap().edit(|layer| layer.set(p, 2));
        assert_eq!(material(), 0);
        live.changed(p, p, Who::Hand, None::<&mut Told>);
        assert_eq!(live.sim().unwrap().world.resource_mut::<voxel_sim::voxels::WorldVoxels>().at(p).1, 2);

        scene.voxels().unwrap().edit(|layer| layer.set(p, 0));
        let mut picture = Told::default();
        live.changed(p, p, Who::Detail, Some(&mut picture));
        assert_eq!(picture.noted, [(p, p)]);
        assert_eq!(live.sim().unwrap().world.resource_mut::<voxel_sim::voxels::WorldVoxels>().at(p).1, 0);
    }

    /// The viewer's frames, with the simulation on a thread of its own,
    /// and a dig beside them: nothing is waited for; the dig lands some
    /// frames on, its pieces' models are known by then, and the pieces
    /// are drawn as bodies once the simulation has been told of them;
    /// and what a key does to the simulation reaches it.
    #[test]
    fn a_dig_beside_a_simulation_on_its_own_thread() {
        let (scene, mut live, camera) = yard(false);
        live.simulate(scene_sim::simulation(&scene).unwrap(), Run::Apart, Vec3::Y, Vec3::ZERO);
        assert!(live.sim().is_none() && live.here().is_none() && live.simulated());
        let mut picture = Told::default();
        live.breaker().unwrap().dig(DVec3::new(505.0, 32.0, 505.0), 1.5, 6.0, 96);
        let (mut landed, mut shown, mut frames) = (0, 0, 0);
        let began = std::time::Instant::now();
        while (landed == 0 || shown == 0) && began.elapsed().as_secs() < 30 {
            live.frame(&camera, Pace::Clock, &mut picture, &mut |change, _| {
                landed += change.models.len();
                Ok(())
            })
            .unwrap();
            shown = shown.max(live.bodies.len());
            frames += 1;
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(landed > 0, "the dig never landed");
        assert!(shown > 0, "none of its {landed} pieces was drawn as a body");
        assert!(live.broken_off().len() >= shown.min(landed));
        assert!(!picture.noted.is_empty(), "the renderer was not told of the dig");
        assert_eq!(picture.asked, frames / 4);
        // J: every body taken out
        live.clear_bodies();
        let began = std::time::Instant::now();
        while !live.bodies.is_empty() && began.elapsed().as_secs() < 30 {
            live.frame(&camera, Pace::Clock, &mut picture, &mut |_, _| Ok(())).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(live.bodies.is_empty(), "bodies are drawn after they were cleared");
    }
}

#[cfg(test)]
mod placement_tests;
