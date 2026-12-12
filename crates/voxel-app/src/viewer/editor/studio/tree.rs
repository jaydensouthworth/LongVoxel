use super::{
    draw::*,
    icons::{self, Icon},
    Action, Focus, Prompt, State,
};
use std::collections::HashSet;
use voxel_scene::{Id, Scene, Stage};

const STEP: f32 = 27.;
const TOP: f32 = 114.;

#[derive(Clone, Copy)]
struct Entry {
    row: usize,
    level: usize,
}

#[derive(Default)]
pub(super) struct Tree {
    revision: Option<u64>,
    selected: Option<Id>,
    expanded: HashSet<Id>,
    visible: Vec<Entry>,
    pub query: String,
    pub offset: usize,
    pub page: usize,
}

impl Tree {
    pub fn rebuild(&mut self) {
        self.revision = None;
    }

    pub fn reveal(&mut self, stage: &Stage, row: usize) {
        let mut current = row;
        while let Some(next) = stage.entities()[current]
            .parent
            .as_ref()
            .and_then(|p| stage.row(&p.0))
        {
            if self.expanded.insert(stage.id(next)) {
                self.rebuild();
            }
            current = next;
        }
    }

    pub fn update(&mut self, scene: &Scene, selected: Option<Id>, height: f32) {
        let stage = scene.stage();
        let page = (((height - TOP - 30.) / STEP).floor() as usize).max(1);
        let selected_changed = self.selected != selected;
        let resize = page != self.page;
        // A reparent or undo can move the same selection beneath a folded branch.
        let moved = self
            .revision
            .is_some_and(|r| r != scene.inspection_revision());
        if selected_changed || moved {
            if let Some(r) = selected.and_then(|id| scene.row_of(id)) {
                self.reveal(stage, r);
            }
            self.selected = selected;
        }
        if self.revision != Some(scene.inspection_revision()) {
            self.visible.clear();
            if self.query.is_empty() {
                // Traverse expanded branches only. Sibling lists are already
                // indexed by the stage. Even a very deep tree uses no recursion.
                let mut stack = vec![(stage.child_rows(None).iter(), 0)];
                while let Some((children, depth)) = stack.last_mut() {
                    let Some(&row) = children.next() else {
                        stack.pop();
                        continue;
                    };
                    let level = *depth;
                    self.visible.push(Entry { row, level });
                    if !stage.child_rows(Some(row)).is_empty()
                        && self.expanded.contains(&stage.id(row))
                    {
                        stack.push((stage.child_rows(Some(row)).iter(), level + 1));
                    }
                }
            } else {
                let term = self.query.to_lowercase();
                for (row, r) in stage.entities().iter().enumerate() {
                    if r.id.0.to_lowercase().contains(&term)
                        || r.name.to_lowercase().contains(&term)
                        || r.parts
                            .0
                            .iter()
                            .any(|(kind, _)| kind.to_lowercase().contains(&term))
                    {
                        self.visible.push(Entry { row, level: 0 });
                    }
                }
            }
            self.revision = Some(scene.inspection_revision());
        }
        self.page = page;
        if selected_changed || resize || moved {
            if let Some(i) = self.index(scene) {
                self.offset = self.offset.clamp((i + 1).saturating_sub(page), i);
            }
        }
        self.scroll(0);
    }

    pub fn toggle(&mut self, id: Id) {
        if !self.expanded.remove(&id) {
            self.expanded.insert(id);
        }
        self.rebuild();
    }

    pub fn collapse_all(&mut self) {
        self.expanded.clear();
        self.rebuild();
    }

    pub fn expanded(&self, id: Id) -> bool {
        self.expanded.contains(&id)
    }

    pub fn scroll(&mut self, n: isize) {
        self.offset = self
            .offset
            .saturating_add_signed(n)
            .min(self.visible.len().saturating_sub(self.page));
    }

    fn index(&self, scene: &Scene) -> Option<usize> {
        let row = scene.row_of(self.selected?)?;
        self.visible.iter().position(|entry| entry.row == row)
    }

    /// Ranges are over the rows actually shown, including any text filter.
    /// End with the cursor row so reversing direction keeps the active end.
    pub fn range(&self, scene: &Scene, anchor: Id, target: Id) -> Vec<Id> {
        let at = |id| {
            scene
                .row_of(id)
                .and_then(|row| self.visible.iter().position(|e| e.row == row))
        };
        let (Some(a), Some(b)) = (at(anchor), at(target)) else {
            return vec![target];
        };
        let mut ids = self.visible[a.min(b)..=a.max(b)]
            .iter()
            .map(|e| scene.stage().id(e.row))
            .collect::<Vec<_>>();
        if a > b {
            ids.reverse();
        }
        ids
    }

    pub fn visible_ids(&self, scene: &Scene) -> Vec<Id> {
        self.visible
            .iter()
            .map(|e| scene.stage().id(e.row))
            .collect()
    }

    pub fn line(&self, n: usize) -> Option<usize> {
        let index = n
            .saturating_sub(1)
            .min(self.visible.len().saturating_sub(1));
        self.visible.get(index).map(|r| r.row)
    }

    pub fn expand_all(&mut self, stage: &Stage) {
        self.expanded.extend(
            (0..stage.entities().len())
                .filter(|&row| !stage.child_rows(Some(row)).is_empty())
                .map(|row| stage.id(row)),
        );
        self.rebuild();
    }

    pub fn align(&mut self, scene: &Scene, lines: usize) {
        if let Some(i) = self.index(scene) {
            self.offset = i.saturating_sub(lines);
            self.scroll(0);
        }
    }

    pub fn relative(&self, scene: &Scene, n: isize) -> Option<usize> {
        let at = self
            .index(scene)
            .map_or(self.offset, |i| i.saturating_add_signed(n));
        self.visible
            .get(at.min(self.visible.len().saturating_sub(1)))
            .map(|e| e.row)
    }

    pub fn edge(&self, last: bool) -> Option<usize> {
        if last {
            self.visible.last()
        } else {
            self.visible.first()
        }
        .map(|e| e.row)
    }
}

pub(super) fn draw(
    ui: &mut Ui,
    state: &State,
    scene: &Scene,
    selected: Option<Id>,
    group: &super::super::selection::Group,
) {
    let tree = &state.tree;
    let stage = scene.stage();
    let w = ui.w;
    let focus = state.focus == Focus::Tree;
    ui.bar(focus);
    ui.target(0., 0., w, 39., Action::Focus(Focus::Tree));
    ui.pane(focus, "^1", Icon::Tree, "hierarchy", w - 44.);
    if state.playing.is_none() {
        ui.small_button(w - 21., 20., Icon::Add, Action::Create);
    } else {
        ui.label(w - 45., 20., 43., Mono, 13., "live", ACCENT);
    }
    ui.search(
        10.,
        48.,
        w - 20.,
        "filter entities",
        &tree.query,
        Prompt::Tree,
        state,
    );

    let fold = ui.target(4., 84., 24., 28., Action::Collapse);
    let world = ui.target(28., 84., w - 32., 28., Action::World);
    let dragging = state.row_drag.as_ref().is_some_and(|d| d.moving);
    if world || state.world.is_some() {
        ui.box_at(
            2.,
            84.,
            w - 4.,
            28.,
            if state.world.is_some() { ACTIVE } else { HOVER },
        );
    }
    ui.icon(Icon::Down, 18., 98., 15., if fold { ACCENT } else { MUTED });
    ui.icon(Icon::Layers, 38., 98., 16., BLUE);
    ui.label(
        54.,
        98.,
        w - 106.,
        Bold,
        15.,
        &format!("{}/", scene.name()),
        BLUE,
    );
    ui.center(
        w - 52.,
        98.,
        46.,
        Mono,
        13.,
        &stage.entities().len().to_string(),
        DIM,
    );
    if dragging && world {
        ui.box_at(4., 110., w - 8., 2., GOLD);
    }
    for (index, &Entry { row, level }) in tree
        .visible
        .iter()
        .skip(tree.offset)
        .take(tree.page)
        .enumerate()
    {
        let y = TOP + index as f32 * STEP;
        let id = stage.id(row);
        let rec = &stage.entities()[row];
        let current = state.world.is_none() && Some(id) == selected;
        let enabled = stage.in_use(row);
        let hot = ui.target(2., y, w - 4., STEP, Action::Entity(id));
        let indent = (level.min(8) as f32 * 16.).min(w * 0.45);
        let number = tree.offset + index + 1;
        let gutter = if w > 240. {
            (tree.visible.len().max(10).ilog10() as f32 + 1.) * 7. + 16.
        } else {
            0.
        };
        let x = gutter + 12. + indent;
        if state.playing.is_none()
            && state.world.is_none()
            && group.contains(id)
            && !current
            && !hot
        {
            ui.box_at(0., y, w - 1., STEP, HOVER);
            ui.box_at(0., y, 2., STEP, ACCENT);
        }
        if current || hot {
            ui.box_at(0., y, w - 1., STEP, if current { ACTIVE } else { HOVER });
            if current {
                ui.box_at(0., y, 3., STEP, ACCENT);
            }
        }
        if dragging && (hot || state.hover == Some(Action::Expand(id))) {
            let ink = if current || group.contains(id) {
                DIM
            } else {
                GOLD
            };
            ui.box_at(x + 1., y + STEP - 2., w - x - 5., 2., ink);
        }
        let cy = y + STEP * 0.5;
        if gutter > 0. {
            let num = number.to_string();
            let width = ui.width(Mono, 13., &num);
            ui.label(
                gutter - width - 8.,
                cy,
                width + 2.,
                Mono,
                13.,
                &num,
                if current { ACCENT } else { DIM },
            );
        }
        for j in 0..level.min(8) {
            let stem = gutter + 12. + j as f32 * 16.;
            if stem >= x {
                break;
            }
            if j + 1 == level {
                ui.box_at(stem, cy, 9., 1., EDGE);
            }
            ui.box_at(
                stem,
                y,
                1.,
                STEP,
                if current { [64, 105, 93] } else { EDGE },
            );
        }
        let children = !stage.child_rows(Some(row)).is_empty();
        if children && tree.query.is_empty() {
            let hovered = ui.target(x - 10., y, 20., STEP, Action::Expand(id));
            ui.icon(
                if tree.expanded(id) {
                    Icon::Down
                } else {
                    Icon::Chevron
                },
                x,
                cy,
                14.,
                if hovered { ACCENT } else { MUTED },
            );
        }
        let kind = icons::entity(rec);
        let tint = match kind {
            Icon::Sun | Icon::Lamp => GOLD,
            Icon::Walker => PURPLE,
            Icon::Camera => BLUE,
            _ if rec.from.is_some() => ACCENT,
            _ => MUTED,
        };
        ui.icon(kind, x + 19., cy, 15., if enabled { tint } else { DIM });
        let label = if rec.name.is_empty() {
            if stage.template_member(row).is_some() && tree.query.is_empty() {
                rec.id.0.rsplit('/').next().unwrap_or(&rec.id.0)
            } else {
                &rec.id.0
            }
        } else {
            &rec.name
        };
        let icon = if !enabled {
            Some(Icon::Close)
        } else if rec.parts.get("Spawn").is_some() {
            Some(Icon::Play)
        } else if rec.from.is_some() {
            Some(Icon::Link)
        } else {
            None
        };
        ui.label(
            x + 35.,
            cy,
            w - x - if icon.is_some() { 68. } else { 47. },
            Mono,
            16.5,
            label,
            if !enabled {
                DIM
            } else if current {
                WHITE
            } else {
                TEXT
            },
        );
        if let Some(i) = icon {
            ui.icon(i, w - 20., cy, 13., if enabled { ACCENT } else { DIM });
        }
    }
    if tree.visible.is_empty() {
        ui.label(
            16.,
            TOP + 17.,
            w - 32.,
            Mono,
            16.,
            "No matching entities",
            MUTED,
        );
    }
    ui.rail(
        super::scroll::Pane::Tree,
        TOP,
        ui.h - TOP - 30.,
        tree.offset,
        tree.visible.len(),
        tree.page,
    );
    ui.box_at(0., ui.h - 29., w, 1., EDGE);
    ui.label(
        14.,
        ui.h - 14.,
        w - 20.,
        Mono,
        13.,
        "j/k move   h/l fold",
        MUTED,
    );
    ui.box_at(w - 1., 0., 1., ui.h, EDGE);
}
