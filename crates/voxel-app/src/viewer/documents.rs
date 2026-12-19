//! Changing the editor document is a full scene boundary. Other than the
//! display, input settings and dock layout, the new scene has the same
//! resources it would get from a clean application start.
use super::*;
use crate::runtime::ActorSet;
use std::{path::PathBuf, sync::Arc};
use voxel_engine::world::PrefabTable;
use voxel_scene::{Overrides, Project, Registry, Scene};

/// The swapchain can outlive several worlds. Assemble the new drawing
/// resources in isolation so failure leaves the current preview usable.
pub(super) struct Layers {
    particles: voxel_engine::particles::ParticleRenderer,
    bodies: voxel_engine::bodies::BodyRenderer,
    gas: voxel_engine::gas::GasRenderer,
    sheet: voxel_engine::sheet::SheetRenderer,
}
impl Layers {
    pub(super) fn new(
        gpu: &mut Gpu,
        renderer: &TraceRenderer,
        format: vk::Format,
        extent: vk::Extent2D,
        prefabs: Option<&PrefabTable>,
        live: Option<&Live>,
        actors: Option<&crate::runtime::Actors>,
    ) -> Result<Self> {
        // Actor depth and MSAA are indexed by physical fragment position.
        // Keep the same headroom as the traced image, including when the
        // first configure is a small tile on a much larger display.
        let frame = renderer.output();
        let body_extent = if frame.width >= extent.width && frame.height >= extent.height {
            vk::Extent2D { width: frame.width, height: frame.height }
        } else {
            extent
        };
        let mut bodies =
            voxel_engine::bodies::BodyRenderer::new(gpu, renderer.set_layout(), format, body_extent)?;
        let gas = (|| {
            if let Some(table) = prefabs {
                bodies.set_prefabs(gpu, table)?;
            }
            if let Some(live) = live {
                bodies.set_models(&live.render_models())?;
                let meshes = &live.animation.meshes;
                bodies.set_meshes(
                    gpu,
                    &meshes.assets().map(|a| a.geometry()).collect::<Vec<_>>(),
                    meshes.joint_count(),
                )?;
                let units = &live.animation.formations.units;
                if let Some(actors) = actors {
                    anyhow::ensure!(
                        units.is_empty(),
                        "game instances and scene formations both own the crowd stream"
                    );
                    bodies.set_crowd(gpu, &actors.models, actors.capacity)?;
                } else {
                    bodies.set_crowd(gpu, units.models(), units.len())?;
                }
                for (slot, shape) in live.broken_off() {
                    bodies.set_dynamic(slot, shape.dims, &shape.mats)?;
                }
            }
            voxel_engine::gas::GasRenderer::new(
                gpu,
                renderer.gas_image(),
                renderer.set_layout(),
                (renderer.width, renderer.height),
                format,
                bodies.depth_view(),
            )
        })();
        let gas = match gas {
            Ok(gas) => gas,
            Err(error) => {
                bodies.destroy(gpu);
                return Err(error);
            }
        };
        let particles = match voxel_engine::particles::ParticleRenderer::new(
            gpu,
            renderer.set_layout(),
            gas.set_layout(),
            format,
        ) {
            Ok(particles) => particles,
            Err(error) => {
                gas.destroy(gpu);
                bodies.destroy(gpu);
                return Err(error);
            }
        };
        let (top, map) = renderer.sheet_images();
        let sheet = match voxel_engine::sheet::SheetRenderer::new(gpu, top, map) {
            Ok(sheet) => sheet,
            Err(error) => {
                particles.destroy(gpu);
                gas.destroy(gpu);
                bodies.destroy(gpu);
                return Err(error);
            }
        };

        Ok(Self {
            particles,
            bodies,
            gas,
            sheet,
        })
    }

    pub(super) fn attach(self, surface: SurfaceImages) -> SwapCtx {
        let Self {
            particles,
            bodies,
            gas,
            sheet,
        } = self;
        SwapCtx {
            surface,
            detail: None,
            grid: None,
            ghost: None,
            particles,
            bodies,
            gas,
            sheet,
        }
    }

    fn install(mut self, swap: &mut SwapCtx, gpu: &mut Gpu) {
        if let Some(detail) = swap.detail.take() { detail.destroy(gpu); }
        if let Some(grid) = swap.grid.take() {
            grid.destroy(gpu);
        }
        std::mem::swap(&mut self.particles, &mut swap.particles);
        std::mem::swap(&mut self.gas, &mut swap.gas);
        std::mem::swap(&mut self.bodies, &mut swap.bodies);
        std::mem::swap(&mut self.sheet, &mut swap.sheet);
        self.particles.destroy(gpu);
        self.gas.destroy(gpu);
        self.bodies.destroy(gpu);
        self.sheet.destroy(gpu);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Open(String),
    Locate { scene: String, entity: String },
    Create { recipe: String, name: String },
    SaveAs(String),
    Variant(String),
    Reload,
    Quit,
}

enum Source {
    File(PathBuf),
    Create(String, String),
    Variant(PathBuf, String),
    Copy(voxel_scene::SceneCopy),
}

pub(super) struct Load {
    registry: Registry,
    project: Project,
    source: Source,
    no_far: bool,
    locate: Option<String>,
}

impl Load {
    pub fn open(self) -> Result<(Scene, PathBuf, Option<String>)> {
        let file = match self.source {
            Source::File(file) => file,
            Source::Create(recipe, name) => {
                self.project.create_scene(&self.registry, &recipe, &name)?
            }
            Source::Variant(base, name) => {
                self.project.create_variant(&self.registry, &base, &name)?
            }
            Source::Copy(copy) => copy.run()?,
        };
        let mut scene = Scene::read(
            &file,
            &self.registry,
            &Overrides {
                no_far: self.no_far,
                ..Default::default()
            },
        )
        .with_context(|| format!("Opening {}", file.display()))?;
        if let Some(id) = &self.locate {
            if scene.id(id).is_none() {
                let place = scene
                    .place_for_entity(id)
                    .map(|p| p.head.name.clone())
                    .with_context(|| format!("{id} is no longer in {}", file.display()))?;
                scene.set_resident(&place, true)?;
                anyhow::ensure!(scene.id(id).is_some(), "{id} is no longer in {place}");
            }
        }
        Ok((scene, self.project.cache_dir, self.locate))
    }
}

impl App {
    pub(super) fn document_action(&mut self, request: Action) -> Result<()> {
        if request == Action::Quit {
            self.exit_requested = true;
            return Ok(());
        }
        anyhow::ensure!(
            self.editor.active && !self.editor.rebuilding(),
            "Editor is busy"
        );
        let project = Project::find(self.scene.root_file())?;
        let (request, locate) = match request {
            Action::Locate { scene, entity } => (Action::Open(scene), Some(entity)),
            req => (req, None),
        };
        let source = match request {
            Action::Open(name) => Source::File(
                project
                    .scene_files()?
                    .remove(&name)
                    .with_context(|| format!("Unknown scene {name:?}"))?,
            ),
            Action::Reload => Source::File(self.scene.root_file().into()),
            Action::Create { recipe, name } => Source::Create(recipe, name),
            Action::Variant(name) => Source::Variant(self.scene.root_file().to_owned(), name),
            Action::SaveAs(name) => {
                self.editor.check_routes("Save As")?;
                Source::Copy(self.scene.plan_save_as(&name)?)
            }
            Action::Quit | Action::Locate { .. } => unreachable!(),
        };
        let work = Load {
            registry: self.scene.registry().clone(),
            project,
            source,
            no_far: self.cfg.no_far,
            locate,
        };
        self.end_navigation(None);
        self.reset_play_input();
        self.begin_open(work)
    }

    /// Use the same gate before allocation and at publication. An editor
    /// document, a replaced actor library, a different material table or
    /// any world-owned simulation/draw data needs a fresh set of layers.
    pub(super) fn can_reuse_draws(
        &self,
        scene: &Scene,
        library: &ActorSet,
        animation: &crate::animation::AnimatedDraw,
        simulated: bool,
        prefabs: Option<&PrefabTable>,
        material_pairs: bool,
    ) -> bool {
        let simple = |a: &crate::animation::AnimatedDraw| {
            a.actors.models().next().is_none()
                && a.meshes.assets().next().is_none()
                && a.formations.units.models().is_empty()
        };
        self.cfg.client.as_ref().is_some_and(|client| match library {
            ActorSet::Shared => client.actors.is_some(),
            ActorSet::Scene => client.actors.is_none(),
            ActorSet::Replace(_) => false,
        }) && self.world.as_ref().is_some_and(|w| w.material_pairs == material_pairs)
            && self.cfg.prefabs.as_ref().is_none_or(|t| t.dims.is_empty())
            && prefabs.is_none_or(|t| t.dims.is_empty())
            && self.live.as_ref().is_some_and(|l| !l.simulated() && simple(&l.animation))
            && !simulated && simple(animation)
            && self.scene.materials().gpu_bytes() == scene.materials().gpu_bytes()
    }

    /// Called only after the new CPU preview and the last upload have
    /// succeeded. The old GPU world stays bound until this succeeds too.
    pub(super) fn publish_document(
        &mut self,
        mut scene: Scene,
        locate: Option<String>,
        live: Live,
        info: WorldInfo,
        prefabs: Option<Arc<PrefabTable>>,
        library: &ActorSet,
    ) -> Result<()> {
        let shared = self.cfg.client.as_ref().and_then(|g| g.actors.as_ref());
        let actors = match library {
            ActorSet::Shared => Some(shared.context("no active game actor library to share")?),
            ActorSet::Replace(a) => Some(a),
            ActorSet::Scene => None,
        };
        let start = scene.start();
        let cam = Camera {
            pos: start.at.into(),
            yaw: start.yaw_deg.to_radians(),
            pitch: start.pitch_deg.to_radians(),
            fov_y: start.fov_deg.to_radians(),
        };
        let tools = crate::viewer_tools::ViewerTools::read(&scene)?;
        let effects = if self.cfg.effects_enabled {
            scene.effects().clone()
        } else {
            Default::default()
        };
        let terrain = scene.terrain()?;
        let spawn = scene.stage().carrying::<voxel_scene::kinds::Spawn>()?;
        let flight = spawn
            .first()
            .map(|(row, _)| scene.stage().part::<alpine::author::Flight>(row))
            .transpose()?
            .flatten()
            .unwrap_or_default();
        let mut edit = self
            .cfg
            .client
            .is_none()
            .then(|| self.editor.for_document(&scene, &live, locate.as_deref()))
            .transpose()?;
        let mut preview_cam = cam;
        if let Some(editor) = edit.as_mut().filter(|_| locate.is_some()) {
            let scale = self.window.as_ref().map_or(1., |w| w.scale_factor());
            let extent = self
                .swap
                .as_ref()
                .context("missing swapchain")?
                .surface
                .extent;
            editor.layout_docks(extent, scale);
            editor.update_scale(scale);
            let shown = editor.viewport(self.cfg.width, self.cfg.height, extent);
            if let Some(eye) = editor.frame_selection(&cam, shown) {
                preview_cam.pos = eye;
            }
        }
        let Some(rebuild::Pending::Starting { world, .. }) = self.rebuild.as_deref() else {
            unreachable!()
        };
        let reuse = self.can_reuse_draws(
            &scene, library, &live.animation, live.simulated(), prefabs.as_deref(), world.material_pairs,
        );
        let gpu = self.gpu.as_mut().context("missing GPU")?;
        let swap = self.swap.as_mut().context("missing swapchain")?;
        let Some(rebuild::Pending::Starting { world, .. }) = self.rebuild.as_deref_mut() else {
            unreachable!()
        };
        let phase = std::time::Instant::now();
        let (lamp_version, lights) = scene.local_lights();
        unsafe {
            gpu.device.device_wait_idle()?;
        }
        let waited = phase.elapsed();
        if reuse {
            let renderer = self.renderer.as_mut().context("missing active renderer")?;
            // Particle storage and pipelines are fixed. An effect index
            // in a live particle, however, belongs to its old scene.
            // Clear that timeline before replacing its effect table.
            if !self.cfg.effects.particle_effects.is_empty() || !effects.particle_effects.is_empty() {
                swap.particles.restart(gpu)?;
            }
            // set_local_lights validates and allocates before publishing.
            // All subsequent bindings use resources already owned here.
            renderer.set_local_lights(gpu, lights)?;
            renderer.set_effects(gpu, &effects)?;
            renderer.set_environment(scene.env());
            renderer.bind_world(gpu, &world.nodes, &world.mats, &world.normals, info);
        } else {
            let mut renderer = self.cfg.trace_for_world(gpu, world)?;

            let layers = (|| {
                renderer.bind_world(gpu, &world.nodes, &world.mats, &world.normals, info);
                renderer.set_materials(gpu, scene.materials())?;
                renderer.set_environment(scene.env());
                renderer.set_local_lights(gpu, lights)?;
                renderer.set_effects(gpu, &effects)?;
                renderer.light_budget = self.cfg.light_budget;
                Layers::new(
                    gpu,
                    &renderer,
                    swap.surface.format,
                    swap.surface.extent,
                    prefabs.as_deref(),
                    Some(&live),
                    actors,
                )
            })();
            let layers = match layers {
                Ok(layers) => layers,
                Err(error) => {
                    renderer.destroy(gpu);
                    return Err(error);
                }
            };
            // None of the following publication steps may fail.
            layers.install(swap, gpu);
            let retired = self.renderer.replace(renderer).unwrap();
            retired.destroy(gpu);
            for f in &mut self.frames {
                f.timings = None;
            }
        }
        let made = phase.elapsed();
        std::mem::swap(self.world.as_mut().unwrap(), world);
        let retired = *self.rebuild.take().unwrap();
        if reuse {
            let rebuild::Pending::Starting { world, .. } = retired else {
                unreachable!()
            };
            world.recycle(gpu);
        } else {
            retired.destroy(gpu);
        }
        self.unapplied.clear();
        self.deferred_input.clear();
        self.before_vista = None;
        self.camera_preview = Default::default();
        self.navigation = Default::default();
        self.walking = None;
        self.shift_turn = 0;
        self.thrown = 0;
        self.cfg.flight = flight;
        self.tour_on = false;
        self.cfg.tour.clear();
        self.cfg.start_camera = cam;
        self.cfg.prefabs = prefabs;
        self.cfg.world = info;
        self.cfg.follow = self.cfg.allow_follow && scene.follows();
        self.cfg.env = scene.env();
        self.cfg.effects = effects;
        self.cfg.ground =
            Arc::new(move |x, z| terrain.as_ref().map_or(0., |g| g.height_m(x, z, 1.)));
        self.cfg.sheet_liquid = scene.role(voxel_scene::kinds::SHEET_LIQUID).unwrap_or(0);
        self.cfg.build_with = tools.build_material(&scene).map_err(|e| e.to_string());
        self.cfg.dig = tools.dig;
        self.env_version = scene.env_version();
        self.materials_version = scene.materials_version();
        self.lamp_version = lamp_version;
        self.emitter_ids = scene.emitters().to_vec();
        self.effects_version = scene.effects_version();
        self.marker_sounds = voxel_scene::audio::MarkerSounds::new(4096);
        self.cam = preview_cam;
        if self.cfg.client.is_none() {
            self.last_frame = Instant::now();
        }
        self.speed = 40.;
        if let Some(mut editor) = edit {
            editor.status(Some(match locate {
                Some(id) => format!("Opened {} / {id}", scene.name()),
                None => format!("Opened {}", scene.name()),
            }));
            self.formation_preview.cancel();
            self.editor.adopt_document(gpu, editor);
        }
        scene.drain();
        let previous = std::mem::replace(&mut self.scene, scene);
        let old = self.live.replace(live);
        let audio = std::mem::take(&mut self.audio);
        let _ = std::thread::Builder::new()
            .name("document-retire".into())
            .spawn(move || drop((old, previous, audio)));
        log::info!(
            "world publication shared {reuse}, drain {:?}, bind {:?}, retire {:?}",
            waited,
            made - waited,
            phase.elapsed() - made
        );
        let label = if self.cfg.client.is_some() {
            "installed scene"
        } else {
            "editor opened"
        };
        log::info!("{label} {}", self.scene.root_file().display());
        Ok(())
    }
}

impl App {
    pub(super) fn close_document(&mut self) -> Result<()> {
        if self.playtest.is_some() {
            self.toggle_playtest()?;
        }
        if self.editor.rebuilding() {
            self.cancel_rebuild("Cancelled".into());
        }
        self.end_navigation(None);
        self.editor.close_graphics();
        self.editor.cancel_drag();
        self.sync_drag_preview();
        let request = self
            .editor
            .request_document(&self.scene, Action::Quit, false);
        self.dock_request(Ok(Some(request)));
        Ok(())
    }
}
