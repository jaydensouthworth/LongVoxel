//! The old preview stays visible throughout a procedural model replacement.
//! World generation and the streamer's large allocations run on workers.
//! The render thread copies a slice of the replacement on each normal frame.
use super::*;
use crate::{
    live::{Options, Preview, Run},
    runtime::{Accept, ActorSet, Destination, Loading, Prepare},
    scene_sim,
    world_budget::{self, Budget},
};
use anyhow::ensure;
use std::sync::{
    mpsc::{self, Receiver, TryRecvError},
    Arc,
};
use voxel_engine::{
    gpu_world::WorldUpload,
    stream::{SharedMaterials, StreamInit, Streamer, TreeDesc},
    world::{PrefabTable, World},
};
use voxel_scene::{RebuildPlan, Scene, StagedScene};

const UPLOAD_BYTES: u64 = 1 << 20;

enum Candidate {
    Edit(Box<StagedScene>),
    Open(Box<Scene>, Option<String>),
    Game(Box<Scene>, ActorSet, Accept),
}
impl Candidate {
    fn scene(&self) -> &Scene {
        match self {
            Self::Edit(s) => s.scene(),
            Self::Open(s, _) | Self::Game(s, ..) => s,
        }
    }
    fn opening(&self) -> bool {
        !matches!(self, Self::Edit(..))
    }
}

struct Settings {
    at: [f64; 3],
    angle: f64,
    follow: bool,
    exact: bool,
    options: Options,
    preview: Option<Preview>,
    simulate: bool,
    sun: Vec3,
    wind: Vec3,
}

pub(super) struct Generated {
    world: World,
    room: [f64; 2],
    bias: f64,
    launch: Launch,
}

pub(super) struct Launch {
    animation: Box<crate::animation::AnimatedDraw>,
    shared_materials: SharedMaterials,
    staged: Candidate,
    trees: Vec<TreeDesc>,
    sampled_angles: Vec<f64>,
    info: WorldInfo,
    settings: Settings,
}

pub(super) struct Ready {
    staged: Candidate,
    info: WorldInfo,
    prefabs: Option<Arc<PrefabTable>>,
    live: Live,
    angle: f64,
}

impl Settings {
    fn generate(self, plan: RebuildPlan) -> Result<Generated> {
        let staged = Candidate::Edit(Box::new(plan.run()?));
        let built = staged.scene().build_voxels_at(self.at, self.angle)?;
        self.generated(staged, built, 1.)
    }

    fn open(self, load: documents::Load, effects: bool) -> Result<Generated> {
        let (scene, cache_dir, locate) = load.open()?;
        self.build(
            Candidate::Open(Box::new(scene), locate),
            effects,
            Some(cache_dir),
            None,
            1.,
        )
    }

    fn game(mut self, job: Prepare, effects: bool, previous_fov: f32) -> Result<Generated> {
        let (
            Destination {
                scene,
                actors,
                cache_dir,
                anchor,
                initial_bias,
            },
            accept,
        ) = job()?;
        // The pixel budget belongs to the display. The angle subtended
        // by a pixel changes when a game switches camera lenses.
        let fov = scene.start().fov_deg.to_radians();
        self.angle *= f64::from((fov * 0.5).tan()) / f64::from((previous_fov * 0.5).tan());
        self.build(
            Candidate::Game(Box::new(scene), actors, accept),
            effects,
            cache_dir,
            anchor,
            initial_bias,
        )
    }

    fn build(
        mut self,
        staged: Candidate,
        effects: bool,
        cache_dir: Option<std::path::PathBuf>,
        anchor: Option<[f64; 3]>,
        initial_bias: f64,
    ) -> Result<Generated> {
        let scene = staged.scene();
        self.at = anchor.unwrap_or_else(|| scene.anchor());
        self.sun = scene.env().sun_dir;
        self.wind = Vec3::from(voxel_scene::sim::gas_wind(if effects {
            scene.effects().wind.as_ref()
        } else {
            None
        }));
        self.follow &= scene.follows();
        self.simulate &= scene.simulates();
        let built = if let Some(cache_dir) = cache_dir.filter(|_| anchor.is_none()) {
            scene.build_voxels(&voxel_scene::OpenOptions {
                cache_dir,
                gen_angle: self.angle,
                quick: None,
            })?
        } else {
            let bias = if self.options.streaming {
                initial_bias
            } else {
                1.
            };
            let mut built = scene.build_voxels_at(self.at, self.angle * bias)?;
            if bias > 1. {
                // Match quick start's room for the finer leaves. The
                // terrain provider can supply a larger worst-case hint.
                let growth = bias.powf(1.85) * 1.05;
                let resident = [
                    built.world.nodes.len() as f64,
                    built.world.material_count as f64,
                ];
                let estimate = scene
                    .terrain()?
                    .map(|g| g.streaming_estimate(self.angle))
                    .unwrap_or_default();
                for (i, n) in built.room.iter_mut().enumerate() {
                    *n = n.max(resident[i] * growth).max(f64::from(estimate[i]));
                }
            }
            built
        };
        self.generated(staged, built, initial_bias)
    }

    fn generated(self, staged: Candidate, mut built: voxel_scene::Built, bias: f64) -> Result<Generated> {
        // Geometry and the incoming draw library must be known before
        // budgeting the simultaneous worlds. Do this once on the builder,
        // without creating a renderer or touching the active scene.
        let scene = staged.scene();
        let mut animation = Box::<crate::animation::AnimatedDraw>::default();
        animation.actors = if matches!(staged, Candidate::Game(..)) {
            scene.animations()?
        } else {
            scene.preview_animations()?
        };
        if staged.opening() {
            animation.meshes = scene.meshes()?;
        }
        animation.formations = crate::animation::Formations::new(scene.crowd()?);
        let shared_materials = if self.options.streaming {
            world_budget::compact(&mut built)
        } else {
            SharedMaterials::default()
        };
        Ok(Generated {
            world: built.world,
            room: built.room,
            bias,
            launch: Launch {
                animation,
                shared_materials,
                staged,
                trees: built.trees,
                sampled_angles: built.sampled_angles,
                info: built.info,
                settings: self,
            },
        })
    }
}

impl Launch {
    fn start(self, world: World, [node_cap, mat_cap]: [u32; 2]) -> Result<Ready> {
        // The upload is finished but the previous scene is still live.
        drop(world.materials_packed);
        let s = self.settings;
        let scene = self.staged.scene();
        let editing = !matches!(self.staged, Candidate::Game(..));
        let simulation = if let Some(preview) = s.preview {
            let mut replacement = scene_sim::simulation(scene)?;
            preview.restore(&mut replacement.sim.world)?;
            Some(replacement)
        } else if s.simulate {
            Some(scene_sim::simulation(scene)?)
        } else {
            None
        };
        let count = self.trees.len();
        let init = StreamInit {
            nodes: world.nodes,
            normals: world_budget::stream_normals(world.normals_packed, node_cap),
            mats_used: world.material_count as u32,
            node_cap,
            mat_cap,
            trees: self.trees,
            registry: scene.materials().clone(),
            gen_angle: s.angle,
            built_for: s.at,
            hysteresis: s.exact.then_some(1.0),
        };
        let streamer = Streamer::from_shared(init, self.sampled_angles, self.shared_materials);
        if s.follow {
            for tree in 0..count {
                streamer.follow(tree, true);
            }
        }
        let mut live = Live::new(streamer, s.options);
        live.animation = *self.animation;
        live.edit_mode(editing);
        if let Some(sim) = simulation {
            live.simulate(sim, Run::Apart, s.sun, s.wind);
        }
        Ok(Ready {
            staged: self.staged,
            live,
            info: self.info,
            angle: s.angle,
            prefabs: world.prefabs,
        })
    }
}

fn worker<T: Send + 'static>(
    job: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<Receiver<Result<T>>> {
    let (send, recv) = mpsc::channel();
    std::thread::Builder::new()
        .name("world-rebuild".into())
        .spawn(move || {
            voxel_engine::stream::background_priority();
            let _ = send.send(job());
        })?;
    Ok(recv)
}

fn poll<T>(rx: &Receiver<Result<T>>) -> Result<Option<T>> {
    match rx.try_recv() {
        Ok(result) => result.map(Some),
        Err(TryRecvError::Empty) => Ok(None),
        Err(TryRecvError::Disconnected) => anyhow::bail!("world rebuild worker stopped"),
    }
}

pub(super) enum Pending {
    Generating(Receiver<Result<Generated>>),
    Reserving(Box<Launch>),
    Uploading {
        transfer: WorldUpload,
        launch: Box<Launch>,
    },
    Starting {
        world: GpuWorld,
        receiver: Receiver<Result<Ready>>,
    },
}

impl Pending {
    pub(super) fn record(
        &mut self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        slot: usize,
    ) -> Result<()> {
        if let Self::Uploading { transfer, launch } = self {
            let bytes = if launch.staged.opening() {
                4 * UPLOAD_BYTES
            } else {
                UPLOAD_BYTES
            };
            transfer.record(d, cb, slot, bytes)?;
        }
        Ok(())
    }
    /// Caller has drained the queue. In-progress CPU results belong to
    /// the worker and will be dropped there if their receiver is gone.
    pub(super) fn destroy(self, gpu: &mut Gpu) {
        match self {
            Self::Generating(_) => {}
            Self::Reserving(_) => WorldUpload::cancel_request(gpu),
            Self::Uploading { transfer, .. } => transfer.cancel(gpu),
            Self::Starting { world, .. } => world.retire(gpu),
        }
    }
}

impl App {
    fn settings_for_open(&self) -> Result<Settings> {
        Ok(Settings {
            at: self.cam.pos.to_array(),
            angle: self.cfg.generation_angle,
            follow: self.cfg.allow_follow,
            exact: self.cfg.exact_stream,
            options: self.live.as_ref().context("No active world")?.options(),
            preview: None,
            simulate: self.cfg.allow_sim,
            sun: self.cfg.env.sun_dir,
            wind: Vec3::ZERO,
        })
    }

    pub(super) fn begin_open(&mut self, load: documents::Load) -> Result<()> {
        let settings = self.settings_for_open()?;
        let effects = self.cfg.effects_enabled;
        self.rebuild = Some(Box::new(Pending::Generating(worker(move || {
            settings.open(load, effects)
        })?)));
        self.editor.mark_opening();
        Ok(())
    }

    pub(super) fn poll_transition(&mut self) {
        let Some(request) = self.cfg.client.as_mut().and_then(|c| c.request.as_mut()) else {
            return;
        };
        let start = request.prepare.take();
        let result = if request.cancelled {
            Err(anyhow::anyhow!("Travel cancelled"))
        } else if let Some(job) = start {
            self.begin_transition(job)
        } else {
            self.advance_rebuild()
        };
        if let Err(error) = result {
            log::info!("scene change stopped: {error:#}");
            self.drop_rebuild();
            if let Some(request) = self.cfg.client.as_mut().and_then(|c| c.request.take()) {
                request.fail(error);
            }
        }
    }
    fn begin_transition(&mut self, job: Prepare) -> Result<()> {
        ensure!(self.rebuild.is_none(), "already building a scene");
        let settings = self.settings_for_open()?;
        let effects = self.cfg.effects_enabled;
        let fov = self.cfg.start_camera.fov_y;
        self.rebuild = Some(Box::new(Pending::Generating(worker(move || {
            settings.game(job, effects, fov)
        })?)));
        Ok(())
    }
    pub(super) fn poll_rebuild(&mut self) {
        if !self.editor.rebuilding() {
            return;
        }
        if let Err(error) = self.advance_rebuild() {
            log::warn!("world rebuild failed: {error:#}");
            self.cancel_rebuild(error.root_cause().to_string());
        }
    }
    pub(super) fn cancel_rebuild(&mut self, why: String) {
        self.drop_rebuild();
        self.editor.cancel_rebuild(why);
    }
    fn drop_rebuild(&mut self) {
        if let (Some(gpu), Some(task)) = (&mut self.gpu, self.rebuild.take()) {
            if !matches!(&*task, Pending::Generating(_) | Pending::Reserving(_)) {
                unsafe {
                    let _ = gpu.device.device_wait_idle();
                }
            }
            task.destroy(gpu);
        }
    }
    fn advance_rebuild(&mut self) -> Result<()> {
        if let Some(plan) = self.editor.take_rebuild() {
            let live = self.live.as_ref().context("no running world")?;
            let settings = Settings {
                at: self.cam.pos.to_array(),
                angle: self.cfg.generation_angle,
                follow: self.cfg.follow,
                exact: self.cfg.exact_stream,
                options: live.options(),
                preview: live.paused_preview()?,
                simulate: false,
                sun: self.cfg.env.sun_dir,
                wind: Vec3::from(voxel_scene::sim::gas_wind(self.cfg.effects.wind.as_ref())),
            };
            self.rebuild = Some(Box::new(Pending::Generating(worker(move || {
                settings.generate(plan)
            })?)));
            return Ok(());
        }
        let gpu = self.gpu.as_ref().context("no renderer device")?;
        match self.rebuild.as_deref().context("missing world rebuild")? {
            Pending::Generating(rx) => {
                let Some(result) = poll(rx)? else {
                    return Ok(());
                };
                let budget = match &result.launch.staged {
                    Candidate::Edit(staged) => {
                        staged.check(&self.scene)?;
                        gpu.memory_available().map(Budget::replacement)
                    }
                    Candidate::Game(scene, actors, _) if self.can_reuse_draws(
                        scene,
                        actors,
                        &result.launch.animation,
                        result.launch.settings.simulate || result.launch.settings.preview.is_some(),
                        result.world.prefabs.as_deref(),
                        result.world.material_pairs || voxel_engine::world::material_pairs_enabled(),
                    ) => {
                        // The renderer, resident palette and instance streams
                        // are already charged to the live heap.
                        WorldUpload::replacement_budget(gpu).map(Budget::replacement)
                    }
                    Candidate::Open(..) | Candidate::Game(..) => {
                        WorldUpload::replacement_budget(gpu)
                            .map(|free| {
                                let actors = match &result.launch.staged {
                                    Candidate::Game(_, ActorSet::Replace(next), _) => Some(next),
                                    Candidate::Game(_, ActorSet::Shared, _) => {
                                        self.cfg.client.as_ref().and_then(|c| c.actors.as_ref())
                                    }
                                    _ => None,
                                };
                                Budget::new(free, self.cfg.width, self.cfg.height).with_actors(actors)
                            })
                    }
                };
                if matches!(result.launch.staged, Candidate::Game(..))
                    && result.launch.settings.options.streaming
                {
                    if let Some(bias) = budget.and_then(|b| b.retry_bias(&result.world, result.bias)) {
                        log::info!("scene change: resizing initial cut to {bias:.1}x to fit concurrent worlds");
                        let effects = self.cfg.effects_enabled;
                        self.rebuild = Some(Box::new(Pending::Generating(worker(move || {
                            // Keep the prepared destination and the original
                            // ticket. Never rerun the game's arrival closure.
                            let Generated { world, launch, .. } = result;
                            drop(world);
                            let Launch { settings, staged, shared_materials, trees, .. } = launch;
                            drop((shared_materials, trees));
                            let at = settings.at;
                            settings.build(staged, effects, None, Some(at), bias)
                        })?)));
                        return Ok(());
                    }
                }
                // The outgoing world is not available for this upload.
                // It does count towards spare capacity for the *following*
                // visit once publication has drained its last readers.
                let retired = self.world.as_ref().map_or(0, GpuWorld::bytes);
                let headroom = self.cfg.client.as_ref()
                    .map_or(0, |c| c.game.transition_headroom()).saturating_sub(retired);
                let budget = budget.map(|b| b.leave_for_next(&result.world, headroom));
                let [nodes, mats] = world_budget::capacities(
                    &result.world,
                    world_budget::room_at_height(&result.world, result.room, self.cfg.generation_height, self.cfg.height),
                    budget,
                    true,
                    gpu.props.limits.max_storage_buffer_range,
                )?;
                let gpu = self.gpu.as_mut().context("no renderer device")?;
                WorldUpload::request(gpu, result.world, nodes, mats)?;
                self.rebuild = Some(Box::new(Pending::Reserving(Box::new(result.launch))));
            }
            Pending::Reserving(_) => {
                let gpu = self.gpu.as_mut().context("no renderer device")?;
                let Some(transfer) = WorldUpload::poll(gpu)? else {
                    return Ok(());
                };
                let Pending::Reserving(launch) = *self.rebuild.take().unwrap() else {
                    unreachable!()
                };
                let (_, total) = transfer.progress();
                if let Some(q) = self.cfg.client.as_mut().and_then(|c| c.request.as_mut()) {
                    q.loading = Loading::Uploading { bytes: 0, total };
                } else {
                    self.editor.status(Some(format!(
                        "Uploading {:.1} MB   Esc cancel",
                        total as f64 * 1e-6
                    )));
                }
                self.rebuild = Some(Box::new(Pending::Uploading { transfer, launch }));
            }
            Pending::Uploading { transfer, .. } if !transfer.ready() => {
                let (done, total) = transfer.progress();
                if let Some(q) = self.cfg.client.as_mut().and_then(|c| c.request.as_mut()) {
                    q.loading = Loading::Uploading { bytes: done, total };
                } else if done != 0 && (done / UPLOAD_BYTES) % 16 == 0 {
                    self.editor.status(Some(format!(
                        "Uploading {}% of {:.1} MB   Esc cancel",
                        done * 100 / total,
                        total as f64 * 1e-6
                    )));
                }
            }
            Pending::Uploading { .. } => {
                let gpu = self.gpu.as_mut().context("no renderer device")?;
                let Pending::Uploading { transfer, launch } = *self.rebuild.take().unwrap() else {
                    unreachable!()
                };
                let (world, cpu) = transfer.finish().ok().expect("all three arrays recorded");
                let caps = [world.node_cap, world.mat_cap];
                match worker(move || launch.start(cpu, caps)) {
                    Ok(receiver) => {
                        self.rebuild = Some(Box::new(Pending::Starting { world, receiver }))
                    }
                    Err(error) => {
                        unsafe {
                            let _ = gpu.device.device_wait_idle();
                        }
                        world.destroy(gpu);
                        return Err(error);
                    }
                }
                if let Some(q) = self.cfg.client.as_mut().and_then(|c| c.request.as_mut()) {
                    q.loading = Loading::Starting;
                } else {
                    self.editor
                        .status(Some("Starting preview   Esc cancel".into()));
                }
            }
            Pending::Starting { receiver, .. } => {
                let Some(ready) = poll(receiver)? else {
                    return Ok(());
                };
                self.install_rebuild(ready)?;
            }
        }
        Ok(())
    }
    fn install_rebuild(&mut self, mut ready: Ready) -> Result<()> {
        let staged = match ready.staged {
            Candidate::Open(scene, locate) => {
                return self.publish_document(
                    *scene,
                    locate,
                    ready.live,
                    ready.info,
                    ready.prefabs,
                    &ActorSet::Scene,
                )
            }
            Candidate::Game(scene, actors, accept) => {
                ensure!(self.cfg.client.is_some(), "missing game client");
                self.publish_document(
                    *scene,
                    None,
                    ready.live,
                    ready.info,
                    ready.prefabs,
                    &actors,
                )?;
                self.cfg.generation_angle = ready.angle;
                let client = self.cfg.client.as_mut().unwrap();
                let old = match actors {
                    ActorSet::Scene => client.actors.take(),
                    ActorSet::Shared => None,
                    ActorSet::Replace(next) => client.actors.replace(next),
                };
                // A ticket is accepted only after every required resource is
                // installed. The next update precedes the first HUD and draw.
                client.request.take();
                accept();
                if let Some(actors) = old {
                    let _ = std::thread::Builder::new()
                        .name("actors-retire".into())
                        .spawn(move || drop(actors));
                }
                return Ok(());
            }
            Candidate::Edit(staged) => staged,
        };
        let ground = staged.scene().terrain()?;
        let gpu = self.gpu.as_mut().context("no GPU")?;
        let swap = self.swap.as_mut().context("no preview window")?;
        let current = self.world.as_mut().context("no current world")?;
        let live = self.live.as_mut().context("no current streamer")?;
        let renderer = self.renderer.as_mut().context("no preview renderer")?;
        let Some(Pending::Starting { world, .. }) = self.rebuild.as_deref_mut() else {
            unreachable!()
        };
        ensure!(
            current.material_pairs == world.material_pairs,
            "material format changed during the rebuild"
        );
        let (inverse, model, retired) = staged.install_with(&mut self.scene, || {
            let units = &ready.live.animation.formations.units;
            swap.bodies.set_world_with_crowd(
                gpu,
                ready.prefabs.as_deref(),
                &ready.live.render_models(),
                units.models(),
                units.len(),
            )
        })?;
        // Model revisions can affect voxel rigs. The posed mesh geometry,
        // animation clock and camera stay where the user left them.
        let actors = std::mem::take(&mut ready.live.animation.actors);
        std::mem::swap(&mut live.animation, &mut ready.live.animation);
        ready.live.animation.replace_actors(actors);
        std::mem::swap(
            &mut live.animation.formations,
            &mut ready.live.animation.formations,
        );
        std::mem::swap(live, &mut ready.live);
        std::mem::swap(current, world);
        self.unapplied.clear();
        self.cfg.ground =
            Arc::new(move |x, z| ground.as_ref().map_or(0., |g| g.height_m(x, z, 1.)));
        self.cfg.prefabs = ready.prefabs;
        self.cfg.world = ready.info;
        renderer.bind_world(
            gpu,
            &current.nodes,
            &current.mats,
            &current.normals,
            ready.info,
        );
        self.rebuild.take().unwrap().destroy(gpu);
        self.scene.drain();
        self.formation_preview.cancel();
        self.editor
            .set_formation_status(super::editor::PreviewStatus::Ready);
        self.editor.finish_rebuild(&self.scene, inverse, model);
        // Stopping large workers and releasing their CPU worlds can take
        // multiple frame intervals. They no longer own any GPU resources.
        let old = ready.live;
        let _ = std::thread::Builder::new()
            .name("world-retire".into())
            .spawn(move || drop((old, retired)));
        log::info!("installed rebuilt procedural world");
        Ok(())
    }
}
