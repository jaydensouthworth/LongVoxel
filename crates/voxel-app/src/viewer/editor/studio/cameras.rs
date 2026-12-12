//! Camera actions share scene edits with the inspector and menu. An
//! explicit name can capture the viewport without selecting the camera
//! first (and losing an active pilot's view).
use super::{draw::*, input::resolve_entity, Action, Editor, Focus, Live, Request, Scene};
use anyhow::{ensure, Context, Result};
use voxel_scene::{Change, Start};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Command {
    Pilot,
    Align,
    Spawn,
    Shot,
}

impl Editor {
    pub(super) fn camera_command(
        &mut self,
        scene: &mut Scene,
        live: Option<&Live>,
        op: Command,
        name: &str,
    ) -> Result<Request> {
        use Command::*;
        if op == Pilot && name.is_empty() && self.studio.state.preview.is_some() {
            self.stop_piloting();
            return Ok(Request::Handled);
        }
        let id = if name.is_empty() {
            ensure!(self.selection_ids().len() <= 1, "Select a single camera");
            self.selected_id().context("Select a camera")?
        } else {
            resolve_entity(scene, name)?
        };
        let row = scene.row_of(id).context("Camera removed")?;
        let rec = &scene.stage().entities()[row];
        ensure!(
            rec.parts.get("View").is_some(),
            "Select a camera or add a View component"
        );
        let label = if rec.name.is_empty() {
            rec.id.0.clone()
        } else {
            rec.name.clone()
        };
        if op == Pilot {
            ensure!(
                scene.stage().in_use(row),
                "Enable the camera and its parents first"
            );
            self.select_dock_row(scene, live, row)?;
            self.focus_dock(Focus::Inspector);
            self.studio.state.preview = Some(id);
            self.status(Some(format!(
                "Piloting {label}    V  Return    Move to fly free"
            )));
            return Ok(Request::Handled);
        }
        let mut edits = Vec::new();
        if matches!(op, Align | Shot) {
            let eye = self.studio.state.camera.context("Viewport not ready")?;
            ensure!(
                self.studio.state.preview != Some(id),
                "Already piloting this camera. Move in the viewport to reframe it"
            );
            edits.push(scene.align_view_change(
                id,
                Start {
                    at: eye.pos.to_array(),
                    yaw_deg: eye.yaw.to_degrees(),
                    pitch_deg: eye.pitch.to_degrees(),
                    fov_deg: eye.fov_y.to_degrees(),
                },
            )?);
        }
        if matches!(op, Spawn | Shot) {
            edits.push(scene.start_view_change(id)?);
        }
        edits.retain(|e| !matches!(e, Change::Group(items) if items.is_empty()));
        let changed = !edits.is_empty();
        if changed {
            self.apply_and_select(scene, Change::Group(edits), Some(id))?;
            if self.studio.state.preview != Some(id) {
                self.stop_piloting();
            }
            self.focus_dock(Focus::Inspector);
        }
        self.status(Some(match op {
            Align => format!("Aligned {label} to the viewport"),
            Spawn => format!("Play camera   {label}"),
            Shot => format!("Aligned {label} and set it as the Play camera"),
            Pilot => unreachable!(),
        }));
        Ok(changed.into())
    }
}

pub(super) fn buttons(ui: &mut Ui, y: f32, start: bool, piloting: bool) {
    let w = (ui.w - 34.) * 0.5;
    for (x, label, op, enabled) in [
        (
            14.,
            if w > 114. { "Align ^Sh-F" } else { "Align" },
            Command::Align,
            !piloting,
        ),
        (
            20. + w,
            if start {
                "[x] Play"
            } else if w > 105. {
                "Set as Play"
            } else {
                "Set Play"
            },
            Command::Spawn,
            !start,
        ),
    ] {
        let hot = enabled && ui.target(x, y, w, 26., Action::Camera(op));
        ui.box_at(
            x,
            y,
            w,
            26.,
            if hot {
                HOVER
            } else if !enabled && op == Command::Spawn {
                ACTIVE
            } else {
                BAR
            },
        );
        ui.center(
            x,
            y + 13.,
            w - 1.,
            Mono,
            14.,
            label,
            if hot || !enabled && op == Command::Spawn {
                ACCENT
            } else if enabled {
                TEXT
            } else {
                DIM
            },
        );
    }
}
