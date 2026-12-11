//! Authored keyboard edits. Scene::apply returns the inverse in the same layer.
use super::{handles::Tool, Editor};
use anyhow::{ensure, Context, Result};
use glam::DVec3;
use voxel_scene::{
    file::raw_of,
    kinds::{Rot, Transform},
    Change, Id, Scene, Target,
};
use winit::keyboard::{KeyCode, ModifiersState};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Command {
    Translate(DVec3),
    Undo,
    Redo,
    Save,
}

impl Command {
    fn key(code: KeyCode, mods: ModifiersState, voxel_m: f64) -> Option<Self> {
        if mods.alt_key() || mods.super_key() {
            return None;
        }
        if mods.control_key() {
            return match (code, mods.shift_key()) {
                (KeyCode::KeyS, false) => Some(Self::Save),
                (KeyCode::KeyZ, false) => Some(Self::Undo),
                (KeyCode::KeyZ, true) | (KeyCode::KeyY, false) => Some(Self::Redo),
                _ => None,
            };
        }
        let axis = match code {
            KeyCode::ArrowRight => DVec3::X,
            KeyCode::ArrowLeft => -DVec3::X,
            KeyCode::ArrowUp => -DVec3::Z,
            KeyCode::ArrowDown => DVec3::Z,
            KeyCode::PageUp => DVec3::Y,
            KeyCode::PageDown => -DVec3::Y,
            _ => return None,
        };
        Some(Self::Translate(
            axis * if mods.shift_key() { 1. } else { voxel_m },
        ))
    }
}

fn translate(scene: &Scene, selected: Id, delta: DVec3) -> Result<Change> {
    let id = scene
        .id_text(selected)
        .context("selected entity has no authored ID")?;
    let stage = scene.stage();
    let record = stage
        .entity(&id.0)
        .context("selected entity no longer exists")?;
    let parent = record.parent.as_ref().and_then(|id| stage.row(&id.0));
    // Positions are stored relative to the parent. Invert its world rotation
    // and scale for a displacement, which has no translation component.
    let local_delta = if let Some(row) = parent {
        let t = stage.placed(row);
        ensure!(
            t.scale.is_finite() && t.scale != 0.,
            "the parent transform has zero or invalid scale"
        );
        t.rot.as_dquat().normalize().conjugate() * delta / f64::from(t.scale)
    } else {
        delta
    };
    let own = scene.typed::<Transform>(selected);
    let at = own
        .as_deref()
        .map_or(DVec3::ZERO, |t| DVec3::from_array(t.at))
        + local_delta;
    ensure!(at.is_finite(), "the resulting position must be finite");
    let target = Target::Entity(id.clone());
    if own.is_some() {
        Ok(Change::Set {
            target,
            kind: "Transform".into(),
            field: "at".into(),
            value: Some(raw_of(&at.to_array())?),
        })
    } else {
        Ok(Change::SetPart {
            target,
            kind: "Transform".into(),
            fields: Some(voxel_scene::Fields::of(&Transform {
                at: at.to_array(),
                ..Default::default()
            })?),
        })
    }
}

#[derive(Default)]
pub(super) struct History {
    undo: Vec<Change>,
    redo: Vec<Change>,
}

impl Editor {
    pub(super) fn apply_edit(&mut self, scene: &mut Scene, change: Change) -> Result<()> {
        let inverse = scene.apply(change)?;
        self.history.undo.push(inverse);
        self.history.redo.clear();
        self.status(None);
        Ok(())
    }

    fn command(&mut self, scene: &mut Scene, command: Command) -> Result<bool> {
        if !self.active {
            return Ok(false);
        }
        match command {
            Command::Translate(delta) => {
                let Some(id) = self.selected_id() else {
                    return Ok(false);
                };
                self.apply_edit(scene, translate(scene, id, delta)?)?;
            }
            Command::Undo | Command::Redo => {
                let (pending, other) = if command == Command::Undo {
                    (&mut self.history.undo, &mut self.history.redo)
                } else {
                    (&mut self.history.redo, &mut self.history.undo)
                };
                let Some(next) = pending.last() else {
                    return Ok(false);
                };
                let inverse = scene.apply(next.clone())?;
                pending.pop();
                other.push(inverse);
                self.refresh_asset_layers(scene)?;
                self.status(None);
            }
            Command::Save => {
                let paths = scene.save()?;
                self.status(Some(if paths.is_empty() {
                    "All changes saved".into()
                } else {
                    format!("Saved {}", scene.name())
                }));
                return Ok(false);
            }
        }
        self.refresh(scene, None)?;
        Ok(true)
    }

    pub(super) fn translate_selection(&mut self, scene: &mut Scene, delta: DVec3) -> Result<bool> {
        self.command(scene, Command::Translate(delta))
    }

    pub(super) fn commit_pose(
        &mut self,
        scene: &mut Scene,
        id: Id,
        tool: Tool,
        world: voxel_scene::WorldTransform,
    ) -> Result<()> {
        let text = scene
            .id_text(id)
            .context("placed model has no authored ID")?
            .clone();
        let stage = scene.stage();
        let record = stage.entity(&text.0).context("missing placed model")?;
        let parent = record
            .parent
            .as_ref()
            .and_then(|p| stage.row(&p.0))
            .map(|i| stage.placed(i))
            .unwrap_or_default();
        let own = scene.typed::<Transform>(id).as_deref().cloned();
        let has_transform = own.is_some();
        let mut local = own.unwrap_or_default();
        let (field, value) = match tool {
            Tool::Move => unreachable!("translation uses its displacement"),
            Tool::Rotate => {
                let [x, y, z, w] = (parent.rot.normalize().conjugate() * world.rot)
                    .normalize()
                    .to_array();
                local.rot = Rot::Quat(x, y, z, w);
                ("rot", raw_of(&local.rot)?)
            }
            Tool::Scale => {
                local.scale = world.scale / parent.scale;
                ensure!(
                    local.scale.is_finite() && local.scale > 0.,
                    "scale must be finite and positive"
                );
                ("scale", raw_of(&local.scale)?)
            }
        };
        let grid = scene
            .placed_model_grid(id)?
            .context("selection is no longer a placed model")?;
        let phase = world
            .at
            .map(|at| (at / scene.frame().voxel_m).rem_euclid(1.) % 1.);
        let grid = grid.transformed(world.rot, world.scale, phase)?;
        let bytes = grid
            .size
            .into_iter()
            .try_fold(1_u64, |n, size| n.checked_mul(u64::from(size)))
            .context("model grid exceeds addressable memory")?;
        if let Some((available, _)) = voxel_engine::world::memory_left() {
            ensure!(
                bytes <= available,
                "transformed model requires {bytes} voxel bytes, {available} are available"
            );
        }
        let target = Target::Entity(text);
        let change = if has_transform {
            Change::Set {
                target,
                kind: "Transform".into(),
                field: field.into(),
                value: Some(value),
            }
        } else {
            Change::SetPart {
                target,
                kind: "Transform".into(),
                fields: Some(voxel_scene::Fields::of(&local)?),
            }
        };
        self.apply_edit(scene, change)?;
        self.refresh(scene, None)
    }

    pub fn key(&mut self, scene: &mut Scene, code: KeyCode, mods: ModifiersState) -> Result<bool> {
        if self.drag.is_some() {
            return Ok(false);
        }
        if self.browse_key(scene, code, mods) { return Ok(false); }
        if let Some(changed) = self.asset_key(scene, code, mods)? {
            return Ok(changed);
        }
        if self.active && mods.is_empty() {
            let tool = match code {
                KeyCode::KeyW => Some(Tool::Move),
                KeyCode::KeyE => Some(Tool::Rotate),
                KeyCode::KeyR => Some(Tool::Scale),
                _ => None,
            };
            if let Some(tool) = tool {
                self.set_tool(tool);
                return Ok(false);
            }
        }
        match Command::key(code, mods, scene.frame().voxel_m) {
            Some(command) => self.command(scene, command),
            None => Ok(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ash::vk;
    use std::path::Path;
    use voxel_engine::types::Camera;
    use voxel_scene::{Overrides, Project, Registry};

    #[test]
    fn move_in_world_axes_undo_redo_and_reopen_a_layered_selection() -> Result<()> {
        let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
        let yard = project.scene("yard").canonicalize()?;
        let file = std::env::temp_dir().join(format!(
            "longvoxel-key-edit-{}.scene.ron",
            std::process::id()
        ));
        let source = format!(
            r#"(format:1, name:"editing", role:Scene, layers:[File({yard:?})],
            entities:[(id:"rig", parts:{{"Transform":(at:(515.0,32.0,507.0),rot:Yaw(90.0),scale:2.0)}})],
            over:(entities:{{"post":(parent:Some(Some("rig")),parts:{{"Transform":(at:(0.0,0.0,0.0),rot:Yaw(-90.0),scale:0.5)}})}}))"#
        );
        std::fs::write(&file, source)?;
        let open = || Scene::read(&file, &Registry::core(), &Overrides::default());
        let mut scene = open()?;
        let pose = |s: &Scene, name: &str| s.stage().placed(s.stage().row(name).unwrap());
        let start = pose(&scene, "post");
        let other = pose(&scene, "start");
        let rig = pose(&scene, "rig");
        let lantern = pose(&scene, "lantern");
        let id = scene.id("post").unwrap();
        let cam = Camera {
            pos: DVec3::new(510., 34., 505.),
            yaw: 0.,
            pitch: 0.,
            fov_y: 60f32.to_radians(),
        };
        let viewport = vk::Rect2D {
            offset: vk::Offset2D { x: 0, y: 150 },
            extent: vk::Extent2D {
                width: 1600,
                height: 900,
            },
        };
        let mut e = Editor::default();
        e.toggle(true);
        e.cursor = Some([
            800. + 450. / f64::from(cam.fov_y * 0.5).tan() * 2. / 5.,
            600.,
        ]);
        e.click(&scene, None, &cam, viewport)?;
        assert_eq!(e.selected_id(), Some(id));
        let none = ModifiersState::empty();
        let ctrl = ModifiersState::CONTROL;
        let shift = ModifiersState::SHIFT;
        let voxel = scene.frame().voxel_m;
        let pos = |s: &Scene| DVec3::from(pose(s, "post").at);
        let initial = DVec3::from(start.at);
        let close = |a: DVec3, b| assert!(a.abs_diff_eq(b, 1e-6), "{a:?} vs {b:?}");
        assert!(e.key(&mut scene, KeyCode::ArrowRight, none)?);
        close(pos(&scene), initial + DVec3::X * voxel);
        assert!(e.key(&mut scene, KeyCode::ArrowUp, none)?);
        assert!(e.key(&mut scene, KeyCode::PageUp, shift)?);
        let moved = initial + (DVec3::X - DVec3::Z) * voxel + DVec3::Y;
        close(pos(&scene), moved);
        close(
            DVec3::from(pose(&scene, "lantern").at),
            DVec3::from(lantern.at) + (moved - initial),
        );
        assert_eq!(pose(&scene, "rig"), rig);
        assert_eq!(pose(&scene, "start"), other);
        assert_eq!(pose(&scene, "post").rot, start.rot);
        assert_eq!(pose(&scene, "post").scale, start.scale);
        assert_eq!(e.selected_id(), Some(id));
        e.key(&mut scene, KeyCode::KeyS, ctrl)?;
        let saved = std::fs::read(&file)?;
        let reopened = open()?;
        close(pos(&reopened), moved);
        assert_eq!(reopened.id("post"), Some(id));
        assert_eq!(pose(&reopened, "start"), other);
        for _ in 0..3 {
            assert!(e.key(&mut scene, KeyCode::KeyZ, ctrl)?);
        }
        close(pos(&scene), initial);
        assert!(!e.key(&mut scene, KeyCode::KeyZ, ctrl)?);
        assert!(e.key(&mut scene, KeyCode::KeyZ, ctrl | shift)?);
        for _ in 0..2 {
            assert!(e.key(&mut scene, KeyCode::KeyY, ctrl)?);
        }
        close(pos(&scene), moved);
        e.key(&mut scene, KeyCode::KeyS, ctrl)?;
        assert_eq!(std::fs::read(&file)?, saved);
        assert!(e.key(&mut scene, KeyCode::KeyZ, ctrl)?);
        assert!(e.key(&mut scene, KeyCode::ArrowLeft, none)?);
        assert!(!e.key(&mut scene, KeyCode::KeyY, ctrl)?);
        assert!(e.key(&mut scene, KeyCode::ArrowDown, none)?);
        assert!(e.key(&mut scene, KeyCode::PageDown, shift)?);
        close(pos(&scene), initial - DVec3::Y);
        e.toggle(false);
        assert!(!e.key(&mut scene, KeyCode::ArrowRight, none)?);
        close(pos(&scene), initial - DVec3::Y);
        std::fs::remove_file(file)?;
        Ok(())
    }
}
