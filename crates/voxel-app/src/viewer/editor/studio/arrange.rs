//! Spatial commands share the viewport's world axes and pivot.
use super::*;
use anyhow::{bail, ensure, Context};
use glam::{DQuat, DVec3};
use voxel_scene::{ReparentMode, SelectionTransform};

impl Editor {
    pub(super) fn move_under(&mut self, scene: &mut Scene, parent: Option<Id>) -> Result<Request> {
        let ids = self.selection_ids();
        ensure!(!ids.is_empty(), "Select at least one branch");
        let change = scene.reparent_selection(&ids, parent, ReparentMode::KeepWorld)?;
        self.apply_group(scene, change, ids)?;
        Ok(Request::Changed)
    }

    pub(super) fn arrange(
        &mut self,
        scene: &mut Scene,
        command: &str,
        arg: &str,
    ) -> Result<Request> {
        let selected = self.selected_id().context("Select an entity")?;
        let pivot = if self.group.multiple() {
            self.focus_point().context("Select a group")?
        } else {
            scene
                .stage()
                .placed(scene.row_of(selected).context("Missing entity")?)
                .at
                .into()
        };
        let mut delta = SelectionTransform {
            pivot,
            ..Default::default()
        };
        match command {
            "group" => {
                let (edit, id) = scene.group_selection(&self.selection_ids(), arg, pivot)?;
                self.apply_and_select(scene, edit, Some(id))?;
                self.focus_dock(Focus::Tree);
                return Ok(Request::Changed);
            }
            "ungroup" => {
                ensure!(
                    arg.is_empty() && !self.group.multiple(),
                    "Select a single group to dissolve"
                );
                let (edit, ids) = scene.ungroup(selected)?;
                self.apply_group(scene, edit, ids)?;
                self.focus_dock(Focus::Tree);
                return Ok(Request::Changed);
            }
            "move" => {
                let args: Vec<_> = arg
                    .split_whitespace()
                    .map(str::parse::<f64>)
                    .collect::<Result<_, _>>()
                    .context("Use :move X Y Z in metres")?;
                ensure!(args.len() == 3, "Use :move X Y Z in metres");
                delta.translation = DVec3::from_slice(&args);
            }
            "rotate" => {
                let (axis, value) = arg
                    .split_once(char::is_whitespace)
                    .context("Use :rotate Y 45 in degrees")?;
                let axis = match axis {
                    "x" | "X" => DVec3::X,
                    "y" | "Y" => DVec3::Y,
                    "z" | "Z" => DVec3::Z,
                    _ => bail!("Use X, Y or Z for the rotation axis"),
                };
                delta.rotation = DQuat::from_axis_angle(
                    axis,
                    value
                        .trim()
                        .parse::<f64>()
                        .context("Enter an angle in degrees")?
                        .to_radians(),
                );
            }
            "scale" => {
                delta.scale = arg
                    .parse()
                    .context("Enter a scale factor, e.g. :scale 1.5")?
            }
            _ => unreachable!(),
        }
        self.apply_transform(scene, delta)?;
        Ok(Request::Changed)
    }
}

pub(super) struct RowDrag {
    pub id: Id,
    pub start: [f64; 2],
    pub moving: bool,
    pub deferred: bool,
}

impl Editor {
    pub(in crate::viewer::editor) fn cancel_row_drag(&mut self) -> bool {
        let state = &mut self.studio.state;
        if state.row_drag.take().is_some() {
            state.dirty = true;
            return true;
        }
        false
    }

    pub(in crate::viewer) fn pointer_up(
        &mut self,
        scene: &mut Scene,
        live: Option<&Live>,
    ) -> Result<bool> {
        if self
            .studio
            .state
            .timeline
            .as_ref()
            .is_some_and(|p| p.dragging())
        {
            return self.release_timeline(scene);
        }
        if self.studio.state.scrub.is_some() {
            return self.release_scrub(scene);
        }
        if self.patrol_release(scene, live)? {
            return Ok(false);
        }
        self.dock_release();
        if let Some(drag) = self.studio.state.asset_drag.take() {
            return self.end_asset_drag(scene, live, drag);
        }
        if let Some(drag) = self.studio.state.row_drag.take() {
            self.studio.state.dirty = true;
            if !drag.moving {
                if drag.deferred {
                    if let Some(row) = scene.row_of(drag.id) {
                        self.select_dock_row(scene, live, row)?;
                    }
                }
                return Ok(false);
            }
            // Resolve from the last painted targets. A release anywhere
            // outside the hierarchy cancels instead of detaching the roots.
            let parent = match self.cursor.and_then(|p| self.studio.action(p)) {
                Some(Action::Entity(id) | Action::Expand(id)) if *id != drag.id => Some(*id),
                Some(Action::World) => None,
                _ => return Ok(false),
            };
            self.move_under(scene, parent)?;
            if let Some(parent) = parent.and_then(|id| scene.row_of(id)) {
                self.studio.state.tree.reveal(scene.stage(), parent);
            }
            return Ok(true);
        }
        self.release_selection(scene, live)?;
        self.release_drag(scene)
    }
}
