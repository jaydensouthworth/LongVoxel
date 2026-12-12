//! The old preview stays visible throughout a procedural model replacement.
//! World generation and the streamer's large allocations run on workers.
//! The render thread copies a slice of the replacement on each normal frame.
use super::*;
use crate::{
    live::{Options, Preview, Run},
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
    stream::{StreamInit, Streamer, TreeDesc},
    world::{PrefabTable, World},
};
use voxel_scene::{RebuildPlan, StagedScene};

const UPLOAD_BYTES: u64 = 1 << 20;

struct Settings {
    at: [f64; 3],
    angle: f64,
    follow: bool,
    exact: bool,
    options: Options,
    preview: Option<Preview>,
    sun: Vec3,
    wind: Vec3,
}

pub(super) struct Generated {
    world: World,
    room: [f64; 2],
    launch: Launch,
}

pub(super) struct Launch {
    staged: StagedScene,
    trees: Vec<TreeDesc>,
    info: WorldInfo,
    settings: Settings,
}

pub(super) struct Ready {
    staged: StagedScene,
    info: WorldInfo,
    prefabs: Option<Arc<PrefabTable>>,
    live: Live,
}

impl Settings {
    fn generate(self, plan: RebuildPlan) -> Result<Generated> {
        let staged = plan.run()?;
        let scene = staged.scene();
        let built = scene.build_voxels_at(self.at, self.angle)?;
        Ok(Generated {
            world: built.world,
            room: built.room,
            launch: Launch {
                staged,
                trees: built.trees,
                info: built.info,
                settings: self,
            },
        })
    }
}

impl Launch {
    fn start(self, world: World, [node_cap, mat_cap]: [u32; 2]) -> Result<Ready> {
        let s = self.settings;
        let scene = self.staged.scene();
        let actors = scene.preview_animations()?;
        let simulation = if let Some(preview) = s.preview {
            let mut replacement = scene_sim::simulation(scene)?;
            preview.restore(&mut replacement.sim.world)?;
            Some(replacement)
        } else {
            None
        };
        let count = self.trees.len();
        let streamer = Streamer::new(StreamInit {
            nodes: world.nodes,
            normals: bytemuck::cast_slice(&world.normals_packed).to_vec(),
            mats_used: world.material_count as u32,
            node_cap,
            mat_cap,
            trees: self.trees,
            registry: scene.materials().clone(),
            gen_angle: s.angle,
            built_for: s.at,
            hysteresis: s.exact.then_some(1.0),
        });
        if s.follow {
            for tree in 0..count {
                streamer.follow(tree, true);
            }
        }
        let mut live = Live::new(streamer, s.options);
        live.animation.actors = actors;
        live.animation.formations = crate::animation::Formations::new(scene.crowd()?);
        live.edit_mode(true);
        if let Some(sim) = simulation {
            live.simulate(sim, Run::Apart, s.sun, s.wind);
        }
        Ok(Ready {
            staged: self.staged,
            live,
            info: self.info,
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
        if let Self::Uploading { transfer, .. } = self {
            transfer.record(d, cb, slot, UPLOAD_BYTES)?;
        }
        Ok(())
    }
    /// Caller has drained the queue. In-progress CPU results belong to
    /// the worker and will be dropped there if their receiver is gone.
    pub(super) fn destroy(self, gpu: &mut Gpu) {
        match self {
            Self::Generating(_) => {}
            Self::Uploading { transfer, .. } => transfer.cancel(gpu),
            Self::Starting { world, .. } => world.destroy(gpu),
        }
    }
}

impl App {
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
        if let (Some(gpu), Some(task)) = (&mut self.gpu, self.rebuild.take()) {
            if !matches!(&*task, Pending::Generating(_)) {
                unsafe {
                    let _ = gpu.device.device_wait_idle();
                }
            }
            task.destroy(gpu);
        }
        self.editor.cancel_rebuild(why);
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
                sun: self.cfg.env.sun_dir,
                wind: Vec3::from(voxel_scene::sim::gas_wind(self.cfg.effects.wind.as_ref())),
            };
            self.rebuild = Some(Box::new(Pending::Generating(worker(move || {
                settings.generate(plan)
            })?)));
            return Ok(());
        }
        let gpu = self.gpu.as_mut().context("no renderer device")?;
        match self.rebuild.as_deref().context("missing world rebuild")? {
            Pending::Generating(rx) => {
                let Some(result) = poll(rx)? else {
                    return Ok(());
                };
                result.launch.staged.check(&self.scene)?;
                let [nodes, mats] = world_budget::capacities(
                    &result.world,
                    result.room,
                    gpu.memory_available().map(Budget::replacement),
                    true,
                    gpu.props.limits.max_storage_buffer_range,
                )?;
                let transfer = WorldUpload::new(gpu, result.world, nodes, mats)?;
                let (_, total) = transfer.progress();
                self.editor.status(Some(format!(
                    "Uploading {:.1} MB   Esc cancel",
                    total as f64 * 1e-6
                )));
                self.rebuild = Some(Box::new(Pending::Uploading {
                    transfer,
                    launch: Box::new(result.launch),
                }));
            }
            Pending::Uploading { transfer, .. } if !transfer.ready() => {
                let (done, total) = transfer.progress();
                if done != 0 && (done / UPLOAD_BYTES) % 16 == 0 {
                    self.editor.status(Some(format!(
                        "Uploading {}% of {:.1} MB   Esc cancel",
                        done * 100 / total,
                        total as f64 * 1e-6
                    )));
                }
            }
            Pending::Uploading { .. } => {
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
                self.editor
                    .status(Some("Starting preview   Esc cancel".into()));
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
        let (inverse, model, retired) = ready.staged.install_with(&mut self.scene, || {
            let units = &ready.live.animation.formations.units;
            swap.bodies.set_world_with_crowd(
                gpu, ready.prefabs.as_deref(), &ready.live.render_models(), units.models(), units.len(),
            )
        })?;
        // Model revisions can affect voxel rigs. The posed mesh geometry,
        // animation clock and camera stay where the user left them.
        let actors = std::mem::take(&mut ready.live.animation.actors);
        std::mem::swap(&mut live.animation, &mut ready.live.animation);
        ready.live.animation.replace_actors(actors);
        std::mem::swap(&mut live.animation.formations, &mut ready.live.animation.formations);
        std::mem::swap(live, &mut ready.live);
        std::mem::swap(current, world);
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
