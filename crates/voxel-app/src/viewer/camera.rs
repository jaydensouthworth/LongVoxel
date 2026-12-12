//! Preview an authored lens and pose without changing the player's camera or the scene.
use super::*;
use voxel_scene::{kinds::View, Id, Scene};

#[derive(Default)]
pub(super) struct CameraPreview {
    sampled: Option<(Option<Id>, u64)>,
    pub(super) original: Option<Camera>,
    exposure: Option<f32>,
}

impl CameraPreview {
    pub fn update(
        &mut self,
        scene: &Scene,
        selected: Option<Id>,
        camera: &mut Camera,
        spawn_fov: &mut f32,
    ) -> Result<bool> {
        let key = (selected, scene.inspection_revision());
        if self.sampled == Some(key) {
            return Ok(false);
        }
        let mut free = self.original.unwrap_or(*camera);
        // The spawn's lens remains the default for free flight, including after an edit or undo.
        let lens = scene.start().fov_deg.to_radians();
        if *spawn_fov != lens {
            *spawn_fov = lens;
            free.fov_y = lens;
        }
        let view = selected.and_then(|id| {
            let text = scene.id_text(id)?;
            let row = scene.stage().row(&text.0)?;
            scene.stage().in_use(row).then_some((id, text))
        });
        let mut next = free;
        let mut exposure = None;
        if let Some((id, text)) = view {
            if let (Some(shot), Some(lens)) = (scene.view(&text.0)?, scene.typed::<View>(id)) {
                next = Camera {
                    pos: shot.at.into(),
                    yaw: shot.yaw_deg.to_radians(),
                    pitch: shot.pitch_deg.to_radians(),
                    fov_y: shot.fov_deg.to_radians(),
                };
                exposure = Some(lens.exposure);
            }
        }
        let changed = camera.pos != next.pos
            || camera.yaw != next.yaw
            || camera.pitch != next.pitch
            || camera.fov_y != next.fov_y
            || self.exposure != exposure;
        self.original = exposure.map(|_| free);
        self.exposure = exposure;
        self.sampled = Some(key);
        *camera = next;
        Ok(changed)
    }

    pub fn environment(&self, scene: &Scene) -> Environment {
        let mut env = scene.env();
        if let Some(value) = self.exposure {
            env.exposure = value;
        }
        env
    }
}

impl App {
    pub(super) fn frame_editor_selection(&mut self) -> Result<()> {
        let (Some(renderer), Some(swap)) = (&self.renderer, &self.swap) else { return Ok(()) };
        let shown = self.editor.viewport(renderer.width, renderer.height, swap.surface.extent);
        self.editor.refresh(&self.scene, self.live.as_ref())?;
        let scale = self.window.as_ref().map_or(1., |w| w.scale_factor());
        self.editor.update_scale(scale);
        let free = self.camera_preview.original.unwrap_or(self.cam);
        if let Some(eye) = self.editor.frame_selection(&free, shown) {
            self.editor.end_camera_preview();
            self.sync_editor_camera()?;
            self.cam.pos = eye;
            self.editor.invalidate_handles();
            if let Some(renderer) = &mut self.renderer { renderer.discard_camera_history(); }
        }
        Ok(())
    }

    pub(super) fn sync_editor_camera(&mut self) -> Result<()> {
        if self.camera_preview.update(
            &self.scene,
            self.editor.preview_view(),
            &mut self.cam,
            &mut self.cfg.start_camera.fov_y,
        )? {
            self.cfg.env = self.camera_preview.environment(&self.scene);
            if let Some(renderer) = &mut self.renderer {
                renderer.set_environment(self.cfg.env);
                renderer.discard_camera_history();
            }
        }
        Ok(())
    }
}
