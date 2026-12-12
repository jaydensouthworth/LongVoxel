//! The Play dock shows companies from the running simulation. Selection
//! never alters the document or the parked Edit selection.
use super::{draw::*, icons::Icon, thumbnail, Action, Editor, Scene, State};
use crate::{animation::MarchStatus, viewer::orders::Tool};
use std::sync::Arc;
use voxel_scene::crowd::Company;

#[derive(Default)]
pub(super) struct Roster {
    pub enabled: bool,
    pub active: bool,
    rows: Arc<[Company]>,
    selected: usize,
    page: usize,
}

impl Editor {
    pub(in crate::viewer) fn set_roster(&mut self, source: Option<(&MarchStatus, bool)>) {
        let s = &mut self.studio.state;
        let r = &mut s.roster;
        let active = source.is_some_and(|(_, active)| active);
        if r.enabled != source.is_some() || r.active != active {
            if active && !r.active && matches!(s.detail, Some(super::Detail::Diagnostic(_))) {
                s.detail = None;
                s.repaint |= 1;
            }
            r.enabled = source.is_some();
            r.active = active;
            r.page = 0;
            s.repaint |= (1 << 1) | (1 << 4) | super::STATUS;
        }
        if let Some((status, true)) = source {
            if !Arc::ptr_eq(&r.rows, &status.companies) {
                r.rows = status.companies.clone();
                r.selected = status.selected;
                s.repaint |= 1 << 4;
            }
        }
    }
}

impl Roster {
    pub(super) fn page(&mut self, p: usize) {
        self.page = p;
    }

    pub(super) fn toggle(&self, ui: &mut Ui, paused: bool) {
        if !self.enabled || ui.w < 329. {
            return;
        }
        let x = ui.w - 135.;
        let disabled = paused && !self.active;
        let hot = !disabled && ui.target(x, 4., 127., 32., Action::Orders(Tool::Toggle));
        if self.active || hot {
            ui.box_at(x, 6., 127., 28., if self.active { ACTIVE } else { HOVER });
        }
        let color = if disabled {
            DIM
        } else if self.active {
            ACCENT
        } else {
            TEXT
        };
        ui.icon(Icon::Walker, x + 15., 20., 16., color);
        ui.label(x + 31., 20., 68., Mono, 16., "orders", color);
        ui.label(x + 98., 20., 24., Mono, 14., "F4", MUTED);
    }

    pub(super) fn draw(&self, ui: &mut Ui, state: &State, scene: &Scene) {
        let w = ui.w;
        let h = ui.h;
        let paused = state.playing == Some(true);
        let cols = ((w - 16.) / 164.).floor().max(1.) as usize;
        let rows = ((h - 54.) / 44.).floor().max(1.) as usize;
        let pages = self.rows.len().div_ceil(cols * rows).max(1);
        let page = self.page.min(pages - 1);
        let count = self.rows.len().saturating_sub(page * cols * rows);
        let lines = count.div_ceil(cols).clamp(1, rows);
        let height = ((h - 54.) / lines as f32).clamp(30., 66.);
        let width = (w - 16.) / cols as f32;
        ui.bar(true);
        ui.icon(Icon::Group, 21., 20., 17., ACCENT);
        ui.label(41., 20., 95., Mono, 16., "companies", ACCENT);
        let mut x = 145.;
        let right = if pages > 1 { w - 118. } else { w - 10. };
        for (label, tool, width) in [
            ("all  ^A", Tool::All, 87.),
            ("clear", Tool::Clear, 67.),
            ("hold  h", Tool::Hold, 87.),
            ("patrol  p", Tool::Patrol, 107.),
        ] {
            if x + width > right {
                break;
            }
            let enabled = !paused && (self.selected != 0 || tool == Tool::All);
            if enabled && ui.target(x, 5., width, 30., Action::Orders(tool)) {
                ui.box_at(x, 6., width, 28., HOVER);
            }
            ui.center(
                x,
                20.,
                width,
                Mono,
                15.,
                label,
                if enabled { TEXT } else { DIM },
            );
            x += width + 4.;
        }
        if right - x > 214. {
            ui.label(
                x + 11.,
                20.,
                right - x - 12.,
                Mono,
                14.,
                &format!("{} selected   +Shift to add", self.selected),
                MUTED,
            );
        }
        if pages > 1 {
            for (p, x, text) in [
                (page.saturating_sub(1), w - 114., "<"),
                ((page + 1).min(pages - 1), w - 36., ">"),
            ] {
                let hot = ui.target(x, 4., 31., 32., Action::RosterPage(p));
                ui.center(
                    x,
                    20.,
                    31.,
                    Mono,
                    17.,
                    text,
                    if hot { WHITE } else { MUTED },
                );
            }
            ui.center(
                w - 85.,
                20.,
                52.,
                Mono,
                14.,
                &format!("{}/{pages}", page + 1),
                TEXT,
            );
        }
        if self.rows.is_empty() {
            ui.label(15., 65., w - 30., Mono, 16., "Reading formations...", MUTED);
        }
        for (index, r) in self
            .rows
            .iter()
            .skip(page * cols * rows)
            .take(cols * rows)
            .enumerate()
        {
            let x = 8. + (index % cols) as f32 * width;
            let y = 48. + (index / cols) as f32 * height;
            let hot = !paused
                && ui.target(
                    x,
                    y,
                    width - 4.,
                    height - 4.,
                    Action::Orders(Tool::Company(r.id)),
                );
            let color = if r.material == 0 {
                PURPLE
            } else {
                thumbnail::albedo(scene.materials().albedo(r.material), 1.)
            };
            let selected = r.selected != 0;
            ui.box_at(
                x,
                y,
                width - 4.,
                height - 4.,
                if hot {
                    HOVER
                } else if selected {
                    ACTIVE
                } else {
                    BAR
                },
            );
            ui.box_at(x + 8., y + 8., 10., 10., color);
            let name = scene
                .id_text(r.id)
                .map_or_else(|| format!("#{}", r.id.0), |id| id.0.to_owned());
            ui.label(
                x + 25.,
                y + 13.,
                width - 35.,
                Mono,
                16.,
                &name,
                if selected { ACCENT } else { TEXT },
            );
            if height >= 42. {
                let n = if selected {
                    format!("{} / {}", r.selected, r.units)
                } else {
                    format!("{} units", r.units)
                };
                let yy = y + height * 0.5 + 7.;
                ui.label(
                    x + 8.,
                    yy,
                    width - 69.,
                    Mono,
                    14.,
                    &n,
                    if selected { WHITE } else { MUTED },
                );
                ui.label(
                    x + width - 57.,
                    yy,
                    44.,
                    Mono,
                    13.,
                    &format!("T{}", r.team),
                    color,
                );
            }
            if selected {
                let ratio = r.selected as f32 / r.units.max(1) as f32;
                ui.box_at(
                    x,
                    y + height - 6.,
                    ((width - 4.) * ratio).max(1.),
                    2.,
                    ACCENT,
                );
            }
        }
    }
}
