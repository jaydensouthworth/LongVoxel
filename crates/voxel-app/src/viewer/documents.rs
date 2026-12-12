//! Changing the editor document is a full scene boundary. Other than the
//! display, input settings and dock layout, the new scene has the same
//! resources it would get from a clean application start.
use super::*;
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
    ) -> Result<Self> {
        let mut bodies =
            voxel_engine::bodies::BodyRenderer::new(gpu, renderer.set_layout(), format, extent)?;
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
                bodies.set_crowd(gpu, units.models(), units.len())?;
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
            grid: None,
            ghost: None,
            particles,
            bodies,
            gas,
            sheet,
        }
    }

    fn install(mut self, swap: &mut SwapCtx, gpu: &mut Gpu) {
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
}

impl Load {
    pub fn open(self) -> Result<(Scene, PathBuf)> {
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
        let scene = Scene::read(
            &file,
            &self.registry,
            &Overrides {
                no_far: self.no_far,
                ..Default::default()
            },
        )
        .with_context(|| format!("Opening {}", file.display()))?;
        Ok((scene, self.project.cache_dir))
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
            Action::Quit => unreachable!(),
        };
        let work = Load {
            registry: self.scene.registry().clone(),
            project,
            source,
            no_far: self.cfg.no_far,
        };
        self.end_navigation(None);
        self.reset_play_input();
        self.begin_open(work)
    }

    /// Called only after the new CPU preview and the last upload have
    /// succeeded. The old GPU world stays bound until this succeeds too.
    pub(super) fn publish_document(
        &mut self,
        mut scene: Scene,
        live: Live,
        info: WorldInfo,
        prefabs: Option<Arc<PrefabTable>>,
    ) -> Result<()> {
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
        let mut editor = self.editor.for_document(&scene, &live)?;
        let gpu = self.gpu.as_mut().context("missing GPU")?;
        let swap = self.swap.as_mut().context("missing swapchain")?;
        let Some(rebuild::Pending::Starting { world, .. }) = self.rebuild.as_deref_mut() else {
            unreachable!()
        };
        unsafe {
            gpu.device.device_wait_idle()?;
        }
        let mut renderer = TraceRenderer::for_world(gpu, self.cfg.width, self.cfg.height, world)?;
        let (lamp_version, lights) = scene.local_lights();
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
        std::mem::swap(self.world.as_mut().unwrap(), world);
        self.rebuild.take().unwrap().destroy(gpu);
        for f in &mut self.frames {
            f.timings = None;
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
        self.cam = cam;
        self.last_frame = Instant::now();
        self.speed = 40.;
        editor.status(Some(format!("Opened {}", scene.name())));
        self.formation_preview.cancel();
        self.editor.adopt_document(gpu, editor);
        scene.drain();
        let previous = std::mem::replace(&mut self.scene, scene);
        let old = self.live.replace(live);
        let audio = std::mem::take(&mut self.audio);
        let _ = std::thread::Builder::new()
            .name("document-retire".into())
            .spawn(move || drop((old, previous, audio)));
        log::info!("editor opened {}", self.scene.root_file().display());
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
