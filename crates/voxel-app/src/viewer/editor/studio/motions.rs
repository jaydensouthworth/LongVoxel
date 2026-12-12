//! A count belongs to one motion, even when a large jump would take
//! thousands of individual key events. Selection only changes at the end.
use super::{Editor, Focus, KeyCode, Live, Scene, State, STATUS};
use anyhow::{Context, Result};
use winit::keyboard::ModifiersState as Mods;
use KeyCode::*;

fn digit(key: KeyCode) -> Option<usize> {
    Some(match key {
        Digit0 | Numpad0 => 0,
        Digit1 | Numpad1 => 1,
        Digit2 | Numpad2 => 2,
        Digit3 | Numpad3 => 3,
        Digit4 | Numpad4 => 4,
        Digit5 | Numpad5 => 5,
        Digit6 | Numpad6 => 6,
        Digit7 | Numpad7 => 7,
        Digit8 | Numpad8 => 8,
        Digit9 | Numpad9 => 9,
        _ => return None,
    })
}

impl State {
    pub fn cancel_motion(&mut self) {
        self.count = None;
        self.chord = None;
        self.repaint |= STATUS;
    }

    pub fn count_digit(&mut self, key: KeyCode, mods: Mods) -> bool {
        if self.focus == Focus::Viewport || self.chord.is_some() || !mods.is_empty() {
            return false;
        }
        let Some(d) = digit(key) else { return false };
        self.count = Some((10 * self.count.unwrap_or(0) + d).min(99_999_999));
        self.repaint |= STATUS;
        true
    }
}

impl Editor {
    pub(super) fn jump_line(
        &mut self,
        scene: &Scene,
        live: Option<&Live>,
        line: usize,
    ) -> Result<()> {
        let selected = self.selected_id();
        let state = &mut self.studio.state;
        state.tree.update(
            scene,
            selected,
            state.layout.tree.h as f32 / state.layout.scale as f32,
        );
        let row = state.tree.line(line).context("No rows in the hierarchy")?;
        self.focus_dock(Focus::Tree);
        if self.group.visual {
            self.range_to(scene, live, scene.stage().id(row))
        } else {
            self.select_dock_row(scene, live, row)
        }
    }

    pub(super) fn fold_motion(
        &mut self,
        scene: &Scene,
        live: Option<&Live>,
        key: KeyCode,
        mods: Mods,
    ) -> Result<()> {
        let selected = self.selected_id();
        let tree = &mut self.studio.state.tree;
        let plain = mods.is_empty();
        match key {
            KeyZ if plain => tree.align(scene, tree.page / 2),
            KeyT if plain => tree.align(scene, 0),
            KeyB if plain => tree.align(scene, tree.page.saturating_sub(1)),
            KeyR if mods == Mods::SHIFT => tree.expand_all(scene.stage()),
            KeyM if mods == Mods::SHIFT => {
                tree.collapse_all();
                // Keep the cursor on a visible root after folding away a child.
                if let Some(mut row) = selected
                    .and_then(|id| scene.row_of(id))
                    .filter(|_| tree.query.is_empty())
                {
                    let stage = scene.stage();
                    while let Some(parent) = stage.entities()[row]
                        .parent
                        .as_ref()
                        .and_then(|p| stage.row(&p.0))
                    {
                        row = parent;
                    }
                    if selected != Some(stage.id(row)) {
                        self.select_dock_row(scene, live, row)?;
                    }
                }
            }
            KeyA | KeyC | KeyO if plain => {
                if let Some(id) = selected {
                    if let Some(row) = scene.row_of(id) {
                        if !scene.stage().child_rows(Some(row)).is_empty()
                            && (key == KeyA || tree.expanded(id) == (key == KeyC))
                        {
                            tree.toggle(id);
                        }
                    }
                }
            }
            _ => {}
        }
        self.studio.state.dirty = true;
        Ok(())
    }
}
