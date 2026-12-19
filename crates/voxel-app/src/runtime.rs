//! Host for an independently packaged game. The binary supplies a registry,
//! entry scene and callbacks. Windowing, streaming and benchmarking stay here.
use anyhow::{ensure, Result};
use glam::{DVec3, Vec2};
use std::{collections::HashSet, path::Path};
use voxel_engine::{
    crowd::{Collector, Frame as Batch, Model},
    overlay::{Overlay, OverlayFont},
    particles::ParticleRenderer,
    types::Camera,
};
use voxel_scene::{Registry, Scene};
use winit::event::{ElementState, MouseScrollDelta, WindowEvent};
use winit::keyboard::PhysicalKey;
pub use winit::{
    event::MouseButton,
    keyboard::{KeyCode, ModifiersState},
};

mod pad;
pub use crate::viewer::gamepad::PadControl;
pub use pad::Gamepad;
mod transition;
pub(crate) use transition::{Accept, Prepare, Request};
pub use transition::{ActorSet, Arrival, Destination, Loading};

/// Edges are ordered and carry their original pointer position or text.
/// Use the held state for continuous movement.
#[derive(Clone, Debug)]
pub enum Input {
    Key {
        code: KeyCode,
        text: Option<String>,
        repeat: bool,
        modifiers: ModifiersState,
    },
    Release(KeyCode),
    Button {
        button: MouseButton,
        down: bool,
        at: Option<Vec2>,
    },
    Scroll {
        lines: Vec2,
        at: Option<Vec2>,
    },
    Focus(bool),
}

#[derive(Default)]
pub struct Controls {
    keys: HashSet<KeyCode>,
    buttons: HashSet<MouseButton>,
    pub events: Vec<Input>,
    pub pad: Gamepad,
    /// Coordinates relative to the overlay in physical pixels.
    pub pointer: Option<Vec2>,
    /// Raw mouse movement while captured.
    pub motion: Vec2,
    pub modifiers: ModifiersState,
    pub focused: bool,
}

impl Controls {
    pub fn held(&self, key: KeyCode) -> bool {
        self.keys.contains(&key)
    }
    pub fn pressed(&self, button: MouseButton) -> bool {
        self.buttons.contains(&button)
    }

    fn finish(&mut self) {
        self.motion = Vec2::ZERO;
        self.events.clear();
        self.pad.finish();
    }

    fn focus(&mut self, focused: bool) {
        self.focused = focused;
        if !focused {
            self.keys.clear();
            self.buttons.clear();
            self.modifiers = ModifiersState::empty();
            self.pointer = None;
            self.finish();
            self.pad.cancel();
        }
        self.events.push(Input::Focus(focused));
    }

    pub(crate) fn event(&mut self, event: &WindowEvent, origin: Vec2, locked: bool) -> bool {
        match event {
            WindowEvent::KeyboardInput {
                event,
                is_synthetic,
                ..
            } => {
                if let PhysicalKey::Code(code) = event.physical_key {
                    if matches!(code, KeyCode::F11 | KeyCode::F12) {
                        return false;
                    }
                    if event.state == ElementState::Pressed {
                        if !*is_synthetic {
                            self.keys.insert(code);
                            self.events.push(Input::Key {
                                code,
                                text: event.text.as_ref().map(ToString::to_string),
                                repeat: event.repeat,
                                modifiers: self.modifiers,
                            });
                        }
                    } else if self.keys.remove(&code) {
                        self.events.push(Input::Release(code));
                    }
                }
            }
            WindowEvent::CursorMoved { position, .. } if !locked => {
                self.pointer = Some(Vec2::new(position.x as f32, position.y as f32) - origin);
            }
            WindowEvent::CursorLeft { .. } => self.pointer = None,
            WindowEvent::MouseInput { button, state, .. } => {
                let down = *state == ElementState::Pressed;
                if down {
                    self.buttons.insert(*button);
                } else {
                    self.buttons.remove(button);
                }
                self.events.push(Input::Button {
                    button: *button,
                    down,
                    at: self.pointer,
                });
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let lines = match *delta {
                    MouseScrollDelta::LineDelta(x, y) => Vec2::new(x, y),
                    MouseScrollDelta::PixelDelta(p) => Vec2::new(p.x as f32, p.y as f32) / 40.,
                };
                self.events.push(Input::Scroll {
                    lines,
                    at: self.pointer,
                });
            }
            WindowEvent::Focused(yes) => {
                self.focus(*yes);
                return false;
            }
            WindowEvent::ModifiersChanged(m) => {
                self.modifiers = m.state();
                return false;
            }
            _ => return false,
        }
        true
    }
}

/// Reusable, model-local voxel animation data. A game can own the instance
/// stream instead of authoring formations in the scene file.
pub struct Actors {
    pub models: Vec<Model>,
    pub capacity: usize,
}

pub(crate) struct Refresh {
    pub lo: [i64; 3],
    pub hi: [i64; 3],
    pub detail_only: bool,
}

impl Refresh {
    // The stream, walker and simulation all take inclusive boxes. A
    // sample exactly on the far boundary belongs to the next box.
    fn new(min: DVec3, max: DVec3, detail_only: bool) -> Option<Self> {
        if !min.is_finite() || !max.is_finite() || !min.cmplt(max).all() {
            return None;
        }
        let metres = f64::from(voxel_engine::VOXEL_SIZE_M);
        let lo = (min / metres).floor().as_i64vec3().to_array();
        let hi = (max / metres).ceil().as_i64vec3().to_array().map(|i| i.saturating_sub(1));
        Some(Self { lo, hi, detail_only })
    }
}

/// Runtime frame. The host owns the camera, display and live scene. Games
/// choose their own simulation clock and policy for loss of focus.
pub struct Frame<'a> {
    pub dt: f64,
    pub elapsed: f64,
    /// Seconds relative to the first measured frame. Negative during warmup.
    pub benchmark: Option<f64>,
    pub low_fps: Option<f32>,
    pub size: [u32; 2],
    pub scale: f32,
    pub input: &'a Controls,
    pub camera: &'a mut Camera,
    pub scene: &'a mut Scene,
    pub audio: &'a mut voxel_audio::Player,
    pub capture_mouse: bool,
    pub quit: bool,
    /// Declare a discontinuous view change. The renderer must not reuse
    /// any samples from the previous projection on this frame.
    pub camera_cut: bool,
    dirty: &'a mut Vec<Refresh>,
    request: &'a mut Option<Request>,
    particles: Option<&'a mut ParticleRenderer>,
}

impl Frame<'_> {
    /// Ask for a one-off burst of a scene effect at a world position in metres.
    /// `scale` multiplies its particle count and source extent. Returns false for
    /// disabled, unknown or distant effects, invalid input or a full queue.
    /// Regular scene emitters share the frame's final particle budget.
    pub fn burst(&mut self, name: &str, at: DVec3, scale: f32) -> bool {
        let Some(particles) = self.particles.as_mut() else { return false };
        particles.burst_named(self.scene.effects(), name, at.to_array(), self.camera.pos.to_array(), scale)
    }

    /// Request a fresh sample after the game changes a procedural layer.
    /// World metres, half-open. Includes both near and distant trees.
    pub fn invalidate(&mut self, min: DVec3, max: DVec3) {
        self.dirty.extend(Refresh::new(min, max, false));
    }

    /// Same coordinates and collision updates as [Self::invalidate].
    /// Use only when the procedural source changes the detailed tree
    /// and guarantees identical samples in every distant tree.
    pub fn invalidate_detail(&mut self, min: DVec3, max: DVec3) {
        self.dirty.extend(Refresh::new(min, max, true));
    }
}

pub struct Hud<'a> {
    pub size: [u32; 2],
    pub scale: f32,
    pub camera: &'a Camera,
    pub overlay: &'a mut Overlay,
    pub font: &'a mut OverlayFont,
}

pub trait Game: 'static {
    fn title(&self) -> &str;
    /// Desired spare device bytes for overlapping an incoming scene
    /// with the active one. Limits adaptive initial detail and optional
    /// streaming growth without changing the live streaming target.
    /// Games with a single persistent scene can use the default.
    fn transition_headroom(&self) -> u64 {
        0
    }
    /// Called once, before building the first world.
    fn start(&mut self, _scene: &mut Scene) -> Result<Option<Actors>> {
        Ok(None)
    }
    fn update(&mut self, frame: &mut Frame<'_>) -> Result<()>;
    fn hud(&mut self, _hud: Hud<'_>) {}
    fn actors(&self, _collector: &mut Collector<'_>) {}
    /// Called on a regular window close or requested quit.
    fn finish(&mut self) -> Result<()> {
        Ok(())
    }
}

/// The caller passes *only* host flags, with no executable name. The entry
/// path belongs to the game's own project even when run from a workspace.
/// --edit opens the same scene with this registry and without game input.
pub fn play(
    entry: &Path,
    registry: Registry,
    game: impl Game,
    options: impl IntoIterator<Item = String>,
) -> Result<()> {
    crate::journal::init();
    let mut args = crate::parse_args(options.into_iter());
    if !args.scene_said {
        args.scene = entry
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("game entry path must be UTF-8"))?
            .to_owned();
        args.scene_said = true;
    }
    ensure!(
        args.game.is_none()
            && args.game_load.is_none()
            && !args.formation_demo
            && !args.bench_orders
            && !args.tour,
        "conflicting input or simulation driver"
    );
    args.view = true;
    let client = (!args.edit).then(|| Client {
        game: Box::new(game),
        actors: None,
        batch: Batch::default(),
        input: Controls::default(),
        dirty: Vec::new(),
        request: None,
    });
    crate::execute(args, registry, client)
}

pub(crate) struct Client {
    pub game: Box<dyn Game>,
    pub actors: Option<Actors>,
    pub batch: Batch,
    pub input: Controls,
    pub dirty: Vec<Refresh>,
    pub request: Option<Request>,
}

impl Client {
    pub(crate) fn attach(&mut self, scene: &mut Scene) -> Result<()> {
        self.actors = self.game.start(scene)?;
        transition::check_actors(self.actors.as_ref())
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn update(
        &mut self,
        dt: f64,
        elapsed: f64,
        benchmark: Option<f64>,
        low_fps: Option<f32>,
        size: [u32; 2],
        scale: f32,
        camera: &mut Camera,
        scene: &mut Scene,
        audio: &mut voxel_audio::Player,
        particles: Option<&mut ParticleRenderer>,
    ) -> Result<(bool, bool, bool)> {
        let mut frame = Frame {
            dt,
            elapsed,
            benchmark,
            low_fps,
            size,
            scale,
            input: &self.input,
            camera,
            scene,
            audio,
            capture_mouse: false,
            quit: false,
            camera_cut: false,
            dirty: &mut self.dirty,
            request: &mut self.request,
            particles,
        };
        self.game.update(&mut frame)?;
        let result = (
            frame.capture_mouse && frame.input.focused,
            frame.quit,
            frame.camera_cut,
        );
        self.input.finish();
        if result.0 {
            self.input.pointer = None;
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn procedural_refresh_respects_exclusive_edges_on_either_side_of_zero() {
        let cell = f64::from(voxel_engine::VOXEL_SIZE_M);
        let a = DVec3::new(-1., -0.25, 2.5) * cell;
        let b = DVec3::new(0., 0.25, 3.) * cell;
        for detail_only in [false, true] {
            let r = Refresh::new(a, b, detail_only).unwrap();
            assert_eq!(r.lo, [-1, -1, 2]);
            assert_eq!(r.hi, [-1, 0, 2]);
            assert_eq!(r.detail_only, detail_only);
        }
        for bad in [DVec3::NAN, DVec3::splat(f64::INFINITY), a, a - DVec3::X] {
            assert!(Refresh::new(a, bad, true).is_none());
        }
    }
    #[test]
    fn focus_loss_cancels_unconsumed_input() {
        let mut c = Controls::default();
        c.focus(true);
        c.keys.insert(KeyCode::KeyW);
        c.buttons.insert(MouseButton::Left);
        c.motion = Vec2::X;
        c.pointer = Some(Vec2::ONE);
        c.focus(false);
        assert!(matches!(&c.events[..], [Input::Focus(false)]));
        assert!(c.keys.is_empty() && c.buttons.is_empty() && c.pointer.is_none());
        assert_eq!(c.motion, Vec2::ZERO);
    }
}
