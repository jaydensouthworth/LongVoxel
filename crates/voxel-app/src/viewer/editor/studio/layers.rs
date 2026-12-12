//! RON write destinations are independent of brush edit stores.
use super::*;
use anyhow::{bail, ensure, Context};

pub(super) fn filename(scene: &Scene, index: usize) -> String {
    let l = &scene.stack().layers()[index];
    l.path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| l.name.clone())
}

fn resolve(scene: &Scene, selected: Option<Id>, name: &str) -> Result<usize> {
    let stack = scene.stack();
    let count = stack.file_layer_count();
    match name {
        "root" => return Ok(count - 1),
        "source" => {
            let row = selected
                .and_then(|id| scene.row_of(id))
                .context("Select an entity first")?;
            return Ok(scene.stage().defining_layer(row));
        }
        _ => {}
    }
    if let Ok(i) = name.parse::<usize>() {
        ensure!((1..=count).contains(&i), "Choose layer 1 through {count}");
        return Ok(i - 1);
    }
    let mut matches = (0..count).filter(|&i| {
        let l = &stack.layers()[i];
        l.name.eq_ignore_ascii_case(name) || filename(scene, i).eq_ignore_ascii_case(name)
    });
    let first = matches
        .next()
        .context("Unknown layer. Use :layers to list scene files")?;
    ensure!(
        matches.next().is_none(),
        "More than one layer has that name. Use its number"
    );
    Ok(first)
}

impl Editor {
    pub(super) fn target_layer(&mut self, scene: &mut Scene, index: Option<usize>) -> Result<()> {
        let Some(i) = index else {
            return self.prompt(Prompt::Command, "layer ");
        };
        ensure!(
            !self.rebuilding()
                && !self.importing()
                && self.drag.is_none()
                && !self.releasing_drag
                && !self.drawing_slab(),
            "Finish the current edit before switching layers"
        );
        ensure!(
            self.studio.state.route.is_none()
                && self.studio.state.material.is_none()
                && self.studio.state.scrub.is_none(),
            "Finish the inspector edit before switching layers"
        );
        ensure!(
            i < scene.stack().file_layer_count(),
            "Scene layer no longer exists"
        );
        scene.set_target(i)?;
        self.cancel_assets();
        self.close_browser();
        let state = &mut self.studio.state;
        state.control = None;
        state.timeline = None;
        state.prefab = None;
        state.dirty = true;
        let file = filename(scene, i);
        let scope = if i + 1 == scene.stack().file_layer_count() {
            "scene"
        } else {
            "shared file"
        };
        self.status(Some(format!(
            "Writing to {file}   {scope}   :layer root  Return to scene"
        )));
        Ok(())
    }

    pub(super) fn layer_command(
        &mut self,
        scene: &mut Scene,
        command: &str,
        arg: &str,
    ) -> Result<Request> {
        match command {
            "layer" | "layers" => {
                let index = if arg.is_empty() {
                    None
                } else {
                    Some(resolve(scene, self.selected_id(), arg)?)
                };
                self.target_layer(scene, index)?;
            }
            "revert" => {
                ensure!(arg.is_empty(), "Use :revert with a selection");
                let ids = self.selection_ids();
                ensure!(!ids.is_empty(), "Select one or more entities");
                let edit = scene.reset_entity_overrides(&ids)?;
                self.apply_group(scene, edit, ids)?;
                self.refresh_asset_layers(scene)?;
                self.status(Some(
                    "Reverted selection in the active layer   u  Undo".into(),
                ));
                return Ok(Request::Changed);
            }
            "wlayer" => {
                ensure!(arg.is_empty(), "Use :wlayer to write the current file");
                self.check_routes("Save")?;
                let i = scene.stack().target();
                if scene.stack().dirty().contains(&i) {
                    scene.write(i)?;
                    self.status(Some(format!("Saved only {}", filename(scene, i))));
                } else {
                    self.status(Some("No entity or definition changes in this layer".into()));
                }
                self.studio.state.dirty = true;
            }
            _ => bail!("Unknown layer action"),
        }
        Ok(Request::Handled)
    }
}
