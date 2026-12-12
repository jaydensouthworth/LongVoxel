//! Keep the inspector and scene visible while comparing a linked instance
//! with its source. Diffing is lazy and only follows the inspected owner.
use super::{draw::*, icons::Icon, *};
use anyhow::{ensure, Context};
use voxel_scene::{OverrideKey, TemplateDiff};
use winit::keyboard::ModifiersState as Mods;

const ROW: f32 = 29.;
const TOP: f32 = 73.;

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) enum Control {
    Handled,
    Open,
    Close,
    Inspect(usize),
    Root,
    Revert(usize),
    Reset,
    Unpack,
    Share,
    Fork,
}

pub(super) struct Panel {
    diff: TemplateDiff,
    selected: Id,
    revision: u64,
    cursor: usize,
    top: usize,
    page: usize,
}

impl Panel {
    fn new(scene: &Scene, selected: Id) -> Result<Self> {
        let diff = scene.template_diff(selected)?;
        Ok(Self {
            cursor: diff
                .changes
                .iter()
                .position(|r| r.id == selected)
                .unwrap_or(0),
            diff,
            selected,
            revision: scene.inspection_revision(),
            top: 0,
            page: 1,
        })
    }

    // Return to the gallery when the user moves on to an unrelated
    // entity, the link is unpacked, or the instance disappears on undo.
    pub(super) fn update(&mut self, scene: &Scene, selected: Option<Id>, height: f32) -> bool {
        let Some(id) = selected else { return false };
        if id != self.selected
            || self.diff.layer != scene.stack().target()
            || self.revision != scene.inspection_revision()
        {
            let Ok(mut next) = Self::new(scene, id) else {
                return false;
            };
            if next.diff.root == self.diff.root {
                if self.selected == id {
                    next.cursor = self.cursor;
                }
                next.top = self.top;
            }
            *self = next;
        }
        self.page = (((height - TOP - footer(height)) / ROW).floor() as usize).max(1);
        self.scroll(0);
        true
    }

    fn valid(&self, scene: &Scene, selected: Id) -> Result<()> {
        ensure!(
            self.selected == selected
                && scene.inspection_revision() == self.revision
                && self.diff.layer == scene.stack().target(),
            "The prefab changed. Review the updated changes"
        );
        Ok(())
    }

    pub(super) fn scroll(&mut self, lines: isize) {
        let n = self.diff.changes.len();
        self.cursor = self
            .cursor
            .saturating_add_signed(lines)
            .min(n.saturating_sub(1));
        self.top = self
            .top
            .min(self.cursor)
            .max((self.cursor + 1).saturating_sub(self.page))
            .min(n.saturating_sub(self.page));
    }

    pub(super) fn draw(&self, ui: &mut Ui, state: &State, scene: &Scene) {
        let w = ui.w;
        let on = state.focus == Focus::Assets;
        let n = self.diff.changes.len();
        let actions = w >= 590.;
        let roomy = w >= 850.;
        let compact = w < 520.;
        ui.target(0., 0., w, ui.h, Action::Focus(Focus::Assets));
        ui.bar(on);
        let mut end = w - 41.;
        let hot = ui.target(end, 0., 41., 39., Action::Prefab(Control::Close));
        ui.icon(
            Icon::Close,
            w - 21.,
            20.,
            16.,
            if hot { WHITE } else { MUTED },
        );
        if w >= 380. {
            for (op, label, width, enabled) in [
                (Control::Unpack, "unpack", 76., roomy),
                (Control::Reset, "reset all", 99., actions),
                (Control::Fork, "fork...", 80., true),
                (Control::Share, "share", 72., true),
            ] {
                if !enabled {
                    continue;
                }
                let usable = n > 0 || matches!(op, Control::Unpack | Control::Fork);
                let accent = op == Control::Share;
                end -= width + 6.;
                let hot = usable && ui.target(end, 6., width, 28., Action::Prefab(op));
                ui.box_at(
                    end,
                    6.,
                    width,
                    28.,
                    if hot {
                        HOVER
                    } else if accent && usable {
                        ACTIVE
                    } else {
                        BASE
                    },
                );
                ui.center(
                    end,
                    20.,
                    width,
                    Mono,
                    15.,
                    label,
                    if !usable {
                        DIM
                    } else if hot {
                        WHITE
                    } else if accent {
                        ACCENT
                    } else {
                        TEXT
                    },
                );
            }
        }
        let title = if compact {
            "prefab".to_string()
        } else {
            format!("prefab / {}", self.diff.template)
        };
        ui.pane(on, "^4", Icon::Link, &title, end - 6.);
        let root = scene
            .id_text(self.diff.root)
            .map(|i| i.0.as_str())
            .unwrap_or("");
        let filename = self
            .diff
            .file
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        let hot = ui.target(0., 40., w * 0.46, 31., Action::Prefab(Control::Root));
        let text = format!("{} / {} members", root, self.diff.members);
        ui.label(
            14.,
            56.,
            w * 0.39 - 16.,
            Bold,
            15.,
            &text,
            if hot { WHITE } else { BLUE },
        );
        if !compact {
            ui.label(w * 0.4, 56., w * 0.6 - 157., Mono, 14., &filename, MUTED);
        }
        ui.label(
            w - 141.,
            56.,
            136.,
            Mono,
            14.,
            &format!("{n} local edit{}", if n == 1 { "" } else { "s" }),
            if n > 0 { GOLD } else { DIM },
        );
        ui.box_at(0., 70., w, 1., EDGE);
        if n == 0 {
            let y = (ui.h + TOP) * 0.5;
            ui.center(
                8.,
                y,
                w - 16.,
                Mono,
                16.,
                "No local changes in this layer",
                MUTED,
            );
            return;
        }

        let left = (w - 103.).max(64.);
        let before = if compact { 0. } else { left * 0.22 };
        let col1 = (left - before) * 0.31;
        let col2 = (left - before) * 0.35;
        let values = col1 + col2;
        for (i, change) in self
            .diff
            .changes
            .iter()
            .enumerate()
            .skip(self.top)
            .take(self.page)
        {
            let y = TOP + ROW * (i - self.top) as f32;
            let active = i == self.cursor;
            let hover = ui.target(0., y, w - 87., ROW, Action::Prefab(Control::Inspect(i)));
            if active || hover {
                ui.box_at(0., y, w, ROW - 1., if active { ACTIVE } else { HOVER });
            }
            if active && on {
                ui.box_at(0., y, 3., ROW - 1., ACCENT);
            }
            let cy = y + ROW / 2.;
            let tint = if active || hover { WHITE } else { TEXT };
            ui.label(
                13.,
                cy,
                col1 - 5.,
                Mono,
                15.,
                &change.member,
                if active { WHITE } else { BLUE },
            );
            ui.label(
                12. + col1,
                cy,
                col2 - 7.,
                Mono,
                15.,
                &key_name(&change.key),
                tint,
            );
            if !compact {
                ui.label(
                    12. + values,
                    cy,
                    before - 6.,
                    Mono,
                    14.,
                    &display(&change.inherited),
                    MUTED,
                );
            }
            ui.label(10. + values + before, cy, 20., Bold, 15., ">", DIM);
            ui.label(
                32. + values + before,
                cy,
                left - values - before - 18.,
                Mono,
                15.,
                &display(&change.value),
                GOLD,
            );
            let revert = ui.target(
                w - 85.,
                y,
                79.,
                ROW - 1.,
                Action::Prefab(Control::Revert(i)),
            );
            if revert {
                ui.box_at(w - 85., y + 2., 77., ROW - 5., HOVER);
            }
            ui.center(
                w - 85.,
                cy,
                79.,
                Mono,
                14.,
                "revert",
                if revert { WHITE } else { ACCENT },
            );
        }
        ui.scroll(TOP, ui.h - TOP - footer(ui.h), self.top, n, self.page);
        if footer(ui.h) > 0. {
            let c = &self.diff.changes[self.cursor];
            let y = ui.h - footer(ui.h);
            ui.box_at(0., y, w, 1., EDGE);
            ui.label(
                14.,
                y + 15.,
                w - 24.,
                Mono,
                14.,
                &format!(
                    "{}  {}   {}  ->  {}",
                    c.member,
                    key_name(&c.key),
                    display(&c.inherited),
                    display(&c.value)
                ),
                TEXT,
            );
        }
    }
}

fn footer(h: f32) -> f32 {
    if h >= 180. {
        30.
    } else {
        0.
    }
}

fn display(s: &str) -> String {
    if s.is_empty() {
        "(none)".into()
    } else {
        s.trim().replace(['\n', '\r'], " ")
    }
}

fn key_name(key: &OverrideKey) -> String {
    match key {
        OverrideKey::Name => "name".into(),
        OverrideKey::Parent => "parent".into(),
        OverrideKey::Enabled => "enabled".into(),
        OverrideKey::Component(name) => name.clone(),
        OverrideKey::Field(kind, field) => format!("{kind}.{field}"),
    }
}

impl Editor {
    fn open_prefab(&mut self, scene: &Scene) -> Result<()> {
        let selected = self
            .selected_id()
            .context("Select a linked prefab or member")?;
        let panel = Panel::new(scene, selected)?;
        self.close_brush();
        self.cancel_assets();
        self.close_browser();
        self.close_world();
        self.studio.state.timeline = None;
        self.studio.state.prefab = Some(panel);
        self.focus_dock(Focus::Assets);
        self.status(None);
        Ok(())
    }

    pub(super) fn prefab_control(
        &mut self,
        scene: &mut Scene,
        live: Option<&Live>,
        op: Control,
    ) -> Result<Request> {
        if op == Control::Handled {
            return Ok(Request::Handled);
        }
        if op == Control::Open {
            self.open_prefab(scene)?;
            return Ok(Request::Handled);
        }
        if op == Control::Close {
            self.studio.state.prefab = None;
            self.focus_dock(Focus::Inspector);
            self.status(None);
            return Ok(Request::Handled);
        }
        let selected = self.selected_id().context("Select a prefab")?;
        let panel = self
            .studio
            .state
            .prefab
            .as_ref()
            .context("Open prefab changes")?;
        panel.valid(scene, selected)?;
        let root = panel.diff.root;
        let change = match op {
            Control::Open | Control::Close | Control::Handled => unreachable!(),
            Control::Inspect(_) | Control::Root => {
                let target = match op {
                    Control::Inspect(i) => {
                        panel.diff.changes.get(i).context("Select an override")?.id
                    }
                    _ => root,
                };
                self.select_dock_row(
                    scene,
                    live,
                    scene.row_of(target).context("Member no longer exists")?,
                )?;
                self.close_world();
                self.focus_dock(Focus::Assets);
                if let Control::Inspect(i) = op {
                    let panel = self.studio.state.prefab.as_mut().unwrap();
                    panel.selected = target;
                    panel.cursor = i;
                    panel.scroll(0);
                }
                return Ok(Request::Handled);
            }
            Control::Revert(i) => {
                let c = panel.diff.changes.get(i).context("Select a change")?;
                scene.revert_template_change(c.id, &c.key)?
            }
            Control::Reset => scene.reset_template_overrides(root)?,
            Control::Unpack => scene.unpack_instance(root)?,
            Control::Fork => {
                self.prompt(Prompt::Command, "fork ")?;
                return Ok(Request::Handled);
            }
            Control::Share => return self.publish_prefab(scene, None),
        };
        self.apply_and_select(scene, change, Some(selected))?;
        self.studio.state.gallery.invalidate();
        self.focus_dock(Focus::Assets);
        if op == Control::Unpack {
            self.studio.state.prefab = None;
            self.focus_dock(Focus::Inspector);
        }
        self.status(Some(
            match op {
                Control::Unpack => "Unpacked prefab",
                Control::Reset => "Reverted instance overrides",
                _ => "Reverted field",
            }
            .into(),
        ));
        Ok(Request::Changed)
    }

    pub(super) fn publish_prefab(
        &mut self,
        scene: &mut Scene,
        name: Option<&str>,
    ) -> Result<Request> {
        let selected = self.selected_id().context("Select a linked instance")?;
        let (notice, change) = if let Some(name) = name {
            ensure!(!name.is_empty(), "Enter a new prefab name");
            (
                format!("Forked {name}    u  Undo"),
                scene.template_variant(selected, name)?.1,
            )
        } else {
            let info = scene.template_diff(selected)?;
            (
                format!("Shared edits to {} in this scene    u  Undo", info.template),
                scene.share_template_changes(selected)?.1,
            )
        };
        self.apply_and_select(scene, change, Some(selected))?;
        self.studio.state.gallery.invalidate();
        if let Some(name) = name {
            self.studio.state.prefab = None;
            self.studio.state.timeline = None;
            let g = &mut self.studio.state.gallery;
            g.filter(Filter::Prefabs);
            g.search(String::new());
            g.update(scene, 0., 0.);
            g.find(name);
            self.focus_dock(Focus::Assets);
        }
        self.status(Some(notice));
        Ok(Request::Changed)
    }

    pub(super) fn prefab_key(
        &mut self,
        key: KeyCode,
        mods: Mods,
        first: bool,
        count: Option<usize>,
        repeat: bool,
    ) -> Option<Action> {
        use KeyCode::*;
        let state = &mut self.studio.state;
        if state.focus != Focus::Assets {
            return None;
        }
        let panel = state.prefab.as_mut()?;
        let n = count.unwrap_or(1) as isize;
        let movement = match key {
            Home => Some(-(panel.cursor as isize)),
            End => Some(isize::MAX),
            KeyG if first || mods.shift_key() => Some(if count.is_some() || first {
                n - 1 - panel.cursor as isize
            } else {
                isize::MAX
            }),
            KeyJ | ArrowDown if mods.is_empty() => Some(n),
            KeyK | ArrowUp if mods.is_empty() => Some(-n),
            PageDown => Some(panel.page as isize),
            PageUp => Some(-(panel.page as isize)),
            _ => None,
        };
        if let Some(by) = movement {
            panel.scroll(by);
            state.repaint |= (1 << 4) | STATUS;
            self.status(None);
            return Some(Action::Prefab(Control::Handled));
        }
        if !mods.is_empty() {
            return None;
        }
        let op = match key {
            Escape => Control::Close,
            Enter | NumpadEnter if panel.diff.changes.is_empty() => Control::Root,
            Enter | NumpadEnter => Control::Inspect(panel.cursor),
            KeyH | ArrowLeft => Control::Root,
            Delete | Backspace => Control::Revert(panel.cursor),
            KeyV => Control::Fork,
            KeyA => Control::Share,
            KeyL | ArrowRight => Control::Inspect(panel.cursor),
            // No gallery card is under this cursor.
            Space | KeyR | KeyD => return Some(Action::Prefab(Control::Handled)),
            _ => return None,
        };
        Some(if repeat {
            Action::Prefab(Control::Handled)
        } else {
            Action::Prefab(op)
        })
    }
}
