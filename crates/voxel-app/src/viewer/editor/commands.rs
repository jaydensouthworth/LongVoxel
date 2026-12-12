//! Authored keyboard edits. Scene::apply returns the inverse in the same layer.
use super::{handles::Tool, Editor};
use anyhow::{ensure, Context, Result};
use glam::DVec3;
use voxel_scene::{
    file::raw_of,
    kinds::Transform,
    Change, Id, Scene, Target,
};
use winit::keyboard::{KeyCode, ModifiersState};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Command {
    Translate(DVec3),
    Duplicate,
    Delete,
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
                (KeyCode::KeyD, false) => Some(Self::Duplicate),
                (KeyCode::KeyS, false) => Some(Self::Save),
                (KeyCode::KeyZ, false) => Some(Self::Undo),
                (KeyCode::KeyZ, true) | (KeyCode::KeyY, false) => Some(Self::Redo),
                _ => None,
            };
        }
        if code == KeyCode::Delete && mods.is_empty() { return Some(Self::Delete); }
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
    let text = scene.id_text(selected).context("selected entity has no authored ID")?;
    let row = scene.stage().row(&text.0).context("missing selected entity")?;
    let mut world = scene.stage().placed(row);
    world.at = (DVec3::from(world.at) + delta).to_array();
    pose_change(scene, selected, Tool::Move, world)
}

pub(super) fn local_pose(scene: &Scene, id: Id, tool: Tool, world: voxel_scene::WorldTransform) -> Result<Transform> {
    let text = scene
        .id_text(id)
        .context("selection has no authored ID")?;
    let stage = scene.stage();
    let record = stage.entity(&text.0).context("missing selected entity")?;
    let parent = record
        .parent
        .as_ref()
        .and_then(|p| stage.row(&p.0))
        .map(|i| stage.placed(i))
        .unwrap_or_default();
    let mut local = scene.typed::<Transform>(id).as_deref().cloned().unwrap_or_default();
    match tool {
        Tool::Move => {
            local.at = parent.local_position(world.at)?;
        }
        Tool::Rotate => {
            local.rot = parent.local_rotation(world.rot)?;
        }
        Tool::Scale => {
            local.scale = world.scale / parent.scale;
            ensure!(
                local.scale.is_finite() && local.scale > 0.,
                "scale must be finite and positive"
            );
        }
    };
    if tool != Tool::Move {
        // A transform may drive an entire branch or a non-voxel actor.
        // Descendant grids are checked by the model pose job.
        let Some(grid) = scene.placed_model_grid(id)? else { return Ok(local) };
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
    }
    Ok(local)
}

pub(super) fn pose_change(scene: &Scene, id: Id, tool: Tool, world: voxel_scene::WorldTransform) -> Result<Change> {
    let local = local_pose(scene, id, tool, world)?;
    let (field, value) = match tool {
        Tool::Move => ("at", raw_of(&local.at)?),
        Tool::Rotate => ("rot", raw_of(&local.rot)?),
        Tool::Scale => ("scale", raw_of(&local.scale)?),
    };
    let target = Target::Entity(scene.id_text(id).context("selection has no authored ID")?.clone());
    Ok(if scene.typed::<Transform>(id).is_some() {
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
    })
}

struct SelectionChange {
    before: Vec<Id>,
    after: Vec<Id>,
}

struct Entry {
    change: Change,
    selection: Option<SelectionChange>,
    pose: Option<voxel_scene::change::TransformHistory>,
    rebuild: bool,
}

#[derive(Clone, Copy)]
enum Operation { Edit, Undo, Redo }

#[derive(Default)]
pub(super) struct History {
    undo: Vec<Entry>,
    redo: Vec<Entry>,
    pending: Option<(Operation, Option<voxel_scene::RebuildPlan>)>,
}

impl Editor {
    pub(super) fn history_depth(&self) -> (usize, usize) {
        (self.history.undo.len(), self.history.redo.len())
    }

    pub(super) fn rebuild_world(&mut self, plan: voxel_scene::RebuildPlan) -> Result<()> {
        self.rebuild(Operation::Edit, plan)
    }

    fn rebuild(&mut self, op: Operation, plan: voxel_scene::RebuildPlan) -> Result<()> {
        ensure!(self.history.pending.is_none(), "world rebuild already in progress");
        self.history.pending = Some((op, Some(plan)));
        self.status(Some("Rebuilding world   Esc cancel".into()));
        Ok(())
    }

    pub fn mark_opening(&mut self) {
        self.opening = true;
        self.status(Some("Opening scene    Esc  Cancel".into()));
    }

    pub fn rebuilding(&self) -> bool { self.opening || self.history.pending.is_some() }

    pub fn take_rebuild(&mut self) -> Option<voxel_scene::RebuildPlan> {
        self.history.pending.as_mut()?.1.take()
    }

    pub fn cancel_rebuild(&mut self, message: String) {
        self.opening = false;
        self.history.pending = None;
        self.status(Some(message));
    }

    /// Advance history only when both the replacement scene and the GPU
    /// buffers are ready. Failure or cancellation leaves both stacks alone.
    pub fn finish_rebuild(&mut self, scene: &Scene, change: Change, model: Option<voxel_scene::import::ImportedModel>) {
        let (op, _) = self.history.pending.take().expect("active world request");
        let entry = Entry { change, selection: None, pose: None, rebuild: true };
        match op {
            Operation::Edit => self.remember_inverse(entry),
            Operation::Undo => {
                self.history.undo.pop();
                self.history.redo.push(entry);
            }
            Operation::Redo => {
                self.history.redo.pop();
                self.history.undo.push(entry);
            }
        }
        self.invalidate_handles();
        self.picture = None;
        if let Some(model) = model {
            self.show_model_revision(&model);
            self.status(Some(format!("Reimported {}", model.name)));
        } else if let Err(error) = self.refresh_asset_layers(scene) {
            self.status(Some(error.to_string()));
        } else {
            self.status(Some("World rebuilt".into()));
            self.material_applied(scene);
        }
    }

    pub(super) fn remember_edit(&mut self, change: Change) {
        self.remember_inverse(Entry { change, selection: None, pose: None, rebuild: false });
    }

    pub(super) fn apply_edit(&mut self, scene: &mut Scene, change: Change) -> Result<()> {
        self.apply_entry(scene, change, None)
    }

    fn apply_entry(&mut self, scene: &mut Scene, change: Change, selection: Option<SelectionChange>) -> Result<()> {
        let inverse = scene.apply(change)?;
        self.remember_inverse(Entry { change: inverse, selection, pose: None, rebuild: false });
        Ok(())
    }

    fn remember_inverse(&mut self, entry: Entry) {
        // Only the newest undo/redo operation retains an extra dense pose.
        if let Some(previous) = self.history.undo.last_mut() { previous.pose = None; }
        self.history.undo.push(entry);
        self.history.redo.clear();
        self.status(None);
    }

    pub(super) fn apply_group(&mut self, scene: &mut Scene, change: Change, after: Vec<Id>) -> Result<()> {
        let before = self.selection_ids();
        self.apply_entry(scene, change, Some(SelectionChange { before, after: after.clone() }))?;
        self.select_ids(scene, None, after)
    }

    pub(super) fn apply_and_select(&mut self, scene: &mut Scene, change: Change, after: Option<Id>) -> Result<()> {
        self.apply_group(scene, change, after.into_iter().collect())
    }

    pub(super) fn apply_transform(&mut self, scene: &mut Scene, delta: voxel_scene::SelectionTransform) -> Result<()> {
        let ids = self.selection_ids();
        let change = scene.transform_selection(&ids, delta)?;
        if !matches!(&change, Change::Group(items) if items.is_empty()) {
            self.apply_group(scene, change, ids)?;
        }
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
                if self.group.multiple() {
                    self.apply_transform(scene, voxel_scene::SelectionTransform {
                        translation: delta, ..Default::default()
                    })?;
                } else {
                    self.apply_edit(scene, translate(scene, id, delta)?)?;
                }
            }
            Command::Duplicate | Command::Delete => {
                let Some(id) = self.selected_id() else { return Ok(false) };
                let (change, after) = if command == Command::Duplicate {
                    scene.duplicate_selection(&self.selection_ids())?
                } else if self.group.multiple() {
                    (scene.delete_selection(&self.selection_ids())?, Vec::new())
                } else {
                    let parent = scene.id_text(id).and_then(|s| scene.stage().entity(&s.0))
                        .and_then(|record| record.parent.as_ref()).and_then(|s| scene.id(&s.0));
                    (scene.delete_branch(id)?, parent.into_iter().collect())
                };
                self.apply_group(scene, change, after)?;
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
                if next.rebuild {
                    let plan = scene.plan_world_change(next.change.clone())?;
                    self.rebuild(if command == Command::Undo { Operation::Undo } else { Operation::Redo }, plan)?;
                    return Ok(false);
                }
                let (inverse, pose) = match &next.pose {
                    Some(pose) => {
                        let (change, reverse) = pose.apply(scene, next.change.clone())?;
                        (change, Some(reverse))
                    }
                    None => (scene.apply(next.change.clone())?, None),
                };
                let selection = pending.pop().unwrap().selection;
                let restore = selection.as_ref().map(|focus| if command == Command::Undo {
                    focus.before.clone()
                } else {
                    focus.after.clone()
                });
                if let Some(previous) = other.last_mut() { previous.pose = None; }
                other.push(Entry { change: inverse, selection, pose, rebuild: false });
                if let Some(ids) = restore {
                    self.select_ids(scene, None, ids)?;
                }
                self.refresh_asset_layers(scene)?;
                self.status(None);
            }
            Command::Save => {
                self.check_routes("Save")?;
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

    pub(super) fn commit_displayed_pose(&mut self, scene: &mut Scene, tool: Tool) -> Result<()> {
        let field = match tool { Tool::Move => "at", Tool::Rotate => "rot", Tool::Scale => "scale" };
        let preview = self.drag_preview.as_ref().context("no displayed pose")?;
        let inverse = preview.before.commit_field(scene, field)?;
        let pose = self.drag_preview.take().unwrap().before.into_history();
        self.remember_inverse(Entry { change: inverse, selection: None, pose: Some(pose), rebuild: false });
        self.refresh(scene, None)
    }

    pub(super) fn entity_actions_y(&self) -> Option<f64> {
        if !self.active || self.graphics.is_some() || self.drag.is_some() || self.palette.is_some() || self.brush.is_some() {
            return None;
        }
        let selected = self.selected.as_ref()?;
        match &self.browser {
            Some(browser) if browser.shows_entity_actions() => Some(243.),
            Some(_) => None,
            None => Some(if selected.placed() { 221. } else { 201. }),
        }
    }

    pub fn entity_action_click(&mut self, scene: &mut Scene, shown: ash::vk::Rect2D) -> Result<Option<bool>> {
        let (Some(y), Some(cursor), Some(picture)) = (self.entity_actions_y(), self.cursor, self.picture.as_ref()) else {
            return Ok(None);
        };
        let rect = picture.rect(super::area(shown));
        let x = (cursor[0] - f64::from(rect.x)) / picture.scale;
        let h = (cursor[1] - f64::from(rect.y)) / picture.scale;
        if !rect.holds(cursor) || !(y - 4. .. y + 18.).contains(&h) { return Ok(None); }
        let command = if (10. .. 167.).contains(&x) { Command::Duplicate }
            else if (180. .. 264.).contains(&x) { Command::Delete }
            else { return Ok(None) };
        self.command(scene, command).map(Some)
    }

    pub fn key(&mut self, scene: &mut Scene, code: KeyCode, mods: ModifiersState) -> Result<bool> {
        if self.drag.is_some() {
            return Ok(false);
        }
        let command = Command::key(code, mods, scene.frame().voxel_m);
        if self.active && code == KeyCode::KeyB && mods.is_empty() {
            self.toggle_brush(scene);
            return Ok(false);
        }
        if self.brush.is_some() {
            match (code, command) {
                (_, Some(cmd @ (Command::Save | Command::Undo | Command::Redo))) => return self.command(scene, cmd),
                (KeyCode::KeyA | KeyCode::KeyH, _) if mods.is_empty() => { self.close_brush(); }
                _ => return Ok(false),
            }
        }
        if let Some(cmd @ (Command::Duplicate | Command::Delete)) = command {
            return if self.entity_actions_y().is_some() { self.command(scene, cmd) } else { Ok(false) };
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
        match command {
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

    #[test]
    fn duplicate_and_delete_layered_branches_restore_selection_and_saved_ids() -> Result<()> {
        let project = std::env::temp_dir().join(format!("lv-copy-{}", std::process::id()));
        std::fs::create_dir_all(&project)?;
        let lower = project.join("studio.layer.ron");
        let weak = include_bytes!("../../../tests/data/camera-preview.layer.ron");
        std::fs::write(&lower, weak)?;
        let file = project.join("scene.ron");
        std::fs::write(&file, r#"(format:1, name:"editing", role:Scene,
            layers:[File("studio.layer.ron")],
            entities:[(id:"local",parent:Some("mount"),parts:{"Light":(radius_m:6.0)})],
            over:(entities:{
                "mount":(name:Some("Tower"),parts:{"Transform":(at:(-2000000.125,9.1,2000000.375))}),
                "mark":(parent:Some(Some("mount")),parts:{"Transform":(at:(3,0,0))}),
            }))"#)?;
        let open = || Scene::read(&file, &Registry::core(), &Overrides::default());
        let mut scene = open()?;
        let mut e = Editor::default();
        e.toggle(true);
        let ctrl = ModifiersState::CONTROL;
        let plain = ModifiersState::empty();
        let root = scene.id("mount").unwrap();
        e.select_row(&scene, None, scene.stage().row("mount").unwrap())?;
        e.key(&mut scene, KeyCode::KeyA, plain)?;
        assert!(e.palette.is_some());
        assert!(!e.key(&mut scene, KeyCode::Delete, plain)?);
        assert!(!e.key(&mut scene, KeyCode::KeyD, ctrl)?);
        e.cancel_assets();
        e.key(&mut scene, KeyCode::KeyH, plain)?;
        assert!(e.id_input(&scene, None, KeyCode::KeyF, None, ctrl)?);
        assert!(e.id_input(&scene, None, KeyCode::Delete, None, plain)?);
        assert!(e.id_input(&scene, None, KeyCode::KeyD, Some("d"), ctrl)?);
        assert!(e.history.undo.is_empty());
        e.close_browser();
        assert!(e.key(&mut scene, KeyCode::KeyD, ctrl)?);
        let copy = e.selected_id().unwrap();
        assert_ne!(copy, root);
        let text = scene.id_text(copy).unwrap().0.clone();
        let child_ids = |s: &Scene, parent: &str| {
            s.stage().child_rows(s.stage().row(parent)).iter()
                .map(|&row| (s.stage().entities()[row].name.clone(), s.stage().id(row)))
                .collect::<std::collections::HashMap<_, _>>()
        };
        let cloned = child_ids(&scene, &text);
        assert_eq!(cloned.len(), 3);
        assert_ne!(cloned["mark"], scene.id("mark").unwrap());
        assert_eq!(scene.placed_bounds(cloned["mark"])?, scene.placed_bounds(scene.id("mark").unwrap())?);
        assert_eq!(scene.stage().entity(&text).unwrap().name, "Tower copy");
        assert!(e.key(&mut scene, KeyCode::KeyZ, ctrl)?);
        assert_eq!(e.selected_id(), Some(root));
        assert!(scene.id(&text).is_none());
        assert!(e.key(&mut scene, KeyCode::KeyY, ctrl)?);
        assert_eq!(e.selected_id(), Some(copy));
        assert_eq!(child_ids(&scene, &text), cloned);
        e.key(&mut scene, KeyCode::KeyS, ctrl)?;
        assert_eq!(child_ids(&open()?, &text), cloned);
        assert!(e.key(&mut scene, KeyCode::Delete, plain)?);
        assert!(e.selected_id().is_none() && scene.id(&text).is_none());
        assert!(e.key(&mut scene, KeyCode::KeyZ, ctrl)?);
        assert_eq!(e.selected_id(), Some(copy));
        assert_eq!(child_ids(&scene, &text), cloned);
        e.select_row(&scene, None, scene.stage().row("mount").unwrap())?;
        assert!(e.key(&mut scene, KeyCode::Delete, plain)?);
        assert!(!scene.stage().in_use(scene.stage().row("mark").unwrap()));
        assert!(scene.stage().in_use(scene.stage().row(&text).unwrap()));
        e.key(&mut scene, KeyCode::KeyS, ctrl)?;
        let reopened = open()?;
        assert!(!reopened.stage().in_use(reopened.stage().row("local").unwrap()));
        assert_eq!(child_ids(&reopened, &text), cloned);
        // The inverse always writes to its original layer, even after switching targets.
        scene.set_target(0)?;
        assert!(e.key(&mut scene, KeyCode::KeyZ, ctrl)?);
        assert_eq!(e.selected_id(), Some(root));
        assert!(scene.stage().in_use(scene.stage().row("mark").unwrap()));
        e.key(&mut scene, KeyCode::KeyS, ctrl)?;
        assert_eq!(std::fs::read(&lower)?, weak);
        scene.set_target(1)?;
        // A locally owned parent can acquire an inherited child via a stronger reparent.
        // Removing that parent row outright would orphan the child in the composed scene.
        scene.apply(Change::Reparent {
            id: voxel_scene::IdText("mark".into()),
            parent: Some(voxel_scene::IdText("local".into())),
        })?;
        let local = scene.id("local").unwrap();
        let revert = scene.apply(scene.delete_branch(local)?)?;
        assert!(scene.id("local").is_some() && !scene.stage().in_use(scene.stage().row("mark").unwrap()));
        scene.apply(revert)?;
        assert!(scene.stage().in_use(scene.stage().row("mark").unwrap()));
        std::fs::remove_dir_all(project)?;
        Ok(())
    }
}
