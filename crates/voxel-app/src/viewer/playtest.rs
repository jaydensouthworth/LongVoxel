//! Keep the editor window, GPU world and streamer alive while the normal
//! game viewport runs against the scene's disposable Play layer.
use super::*;

pub(super) struct Playtest {
    preview: crate::live::EditState,
    camera: Camera,
    lens: camera::CameraPreview,
    speed: f32,
    hud: bool,
    thrown: usize,
    before_vista: Option<(DVec3, f32)>,
    time: f64,
    running: Option<Instant>,
}

impl Playtest {
    pub(super) fn paused(&self) -> bool {
        self.running.is_none()
    }

    pub(super) fn seconds(&self) -> f64 {
        self.time
            + self
                .running
                .map_or(0., |start| start.elapsed().as_secs_f64())
    }
}

impl App {
    pub(super) fn reset_play_input(&mut self) {
        self.set_locked(false);
        self.input.state.clear();
        self.jump_pressed = false;
        self.gamepads.invalidate();
        self.last_frame = Instant::now();
    }

    fn refresh_play_view(&mut self) {
        self.orders=None;
        self.reset_play_input();
        self.governor = graphics::governor(self.cfg.display.settings);
        self.cfg.env = self.camera_preview.environment(&self.scene);
        if let Some(renderer) = &mut self.renderer {
            renderer.set_environment(self.cfg.env);
            renderer.discard_camera_history();
        }
        if let Some(window) = &self.window {
            window.set_title(if self.playtest.is_some() {
                "LongVoxel · Play"
            } else {
                "LongVoxel · Edit"
            });
        }
        self.audio = voxel_audio::Player::default();
        self.marker_sounds = voxel_scene::audio::MarkerSounds::new(4096);
    }

    pub(super) fn toggle_playtest(&mut self) -> Result<()> {
        if self.playtest.is_some() {
            return self.stop_playtest();
        }
        self.editor.can_start_play()?;
        let live = self.live.as_mut().context("the viewport is closed")?;
        if let (Some(gpu), Some(swap)) = (&self.gpu, &mut self.swap) {
            swap.particles.restart(gpu)?;
        }
        let preview = live.begin_play(&mut self.scene)?;
        self.playtest = Some(Box::new(Playtest {
            preview,
            camera: self.cam,
            lens: std::mem::take(&mut self.camera_preview),
            speed: self.speed,
            hud: self.hud_enabled,
            thrown: std::mem::take(&mut self.thrown),
            before_vista: self.before_vista.take(),
            time: 0.,
            running: Some(Instant::now()),
        }));
        let start = self.scene.start();
        self.cam = Camera {
            pos: start.at.into(),
            yaw: start.yaw_deg.to_radians(),
            pitch: start.pitch_deg.to_radians(),
            fov_y: start.fov_deg.to_radians(),
        };
        self.speed = 40.;
        self.hud_enabled = self.cfg.hud;
        self.editor.set_playing(Some(false));
        self.refresh_play_view();
        log::info!("Play {} in viewport", self.scene.name());
        Ok(())
    }

    pub(super) fn pause_playtest(&mut self, step: bool) -> Result<()> {
        let play = self.playtest.as_mut().context("Play a scene first")?;
        let live = self.live.as_mut().context("the viewport is closed")?;
        if step || !play.paused() {
            play.time = play.seconds();
            play.running = None;
            live.edit_mode(true);
        } else {
            play.running = Some(Instant::now());
            live.edit_mode(false);
        }
        self.editor.set_playing(Some(play.paused()));
        if step {
            live.step_play(play.preview.dt)?;
            play.time += play.preview.dt;
            self.editor.status(Some(format!(
                "Stepped to {:.4} s    F7  Step    F6  Resume    F5  Stop",
                play.time
            )));
        }
        log::info!(
            "{} {} at {:.4} s",
            if step {
                "Step"
            } else if play.paused() {
                "Pause"
            } else {
                "Resume"
            },
            self.scene.name(),
            play.time
        );
        self.reset_play_input();
        Ok(())
    }

    fn stop_playtest(&mut self) -> Result<()> {
        let play = self.playtest.take().context("no active playtest")?;
        self.leave_walk();
        self.cam = play.camera;
        self.camera_preview = play.lens;
        self.speed = play.speed;
        self.hud_enabled = play.hud;
        self.thrown = play.thrown;
        self.before_vista = play.before_vista;
        self.editor.set_playing(None);
        let boxes = self
            .live
            .as_mut()
            .unwrap()
            .end_play(&mut self.scene, play.preview);
        self.refresh_play_view();
        let boxes = boxes?;
        let live = self.live.as_mut().unwrap();
        for &(lo, hi) in &boxes {
            live.changed(lo, hi, Who::Hand, self.renderer.as_mut());
        }
        if let (Some(gpu), Some(swap)) = (&self.gpu, &mut self.swap) {
            swap.particles.restart(gpu)?;
            for (slot, shape) in live.broken_off() {
                swap.bodies.set_dynamic(slot, shape.dims, &shape.mats)?;
            }
        }
        self.editor.invalidate_handles();
        self.editor
            .status(Some("Play stopped    Restored edit scene".into()));
        log::info!(
            "Stop {} and restore {} regions",
            self.scene.name(),
            boxes.len()
        );
        Ok(())
    }
}
