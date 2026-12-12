//! Virtualized asset tiles. Keep previews of recently visible models only.
use super::{
    draw::*,
    icons::Icon,
    thumbnail::{self, Thumbnail},
    Action, Focus, Prompt, State,
};
use std::collections::HashMap;
use voxel_scene::Scene;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(super) enum Filter {
    #[default]
    All,
    Models,
    Prefabs,
    Materials,
}
impl Filter {
    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Models => "Models",
            Self::Prefabs => "Prefabs",
            Self::Materials => "Materials",
        }
    }
}

#[derive(Default)]
pub(super) struct Gallery {
    items: Vec<(Filter, String)>,
    pub query: String,
    pub filter: Filter,
    pub offset: usize,
    pub selected: usize,
    pub columns: usize,
    rows: usize,
    height: f32,
    revision: Option<u64>,
    material_version: u64,
    thumbs: HashMap<String, Option<Thumbnail>>,
}

impl Gallery {
    pub fn invalidate(&mut self) {
        self.revision = None;
        self.thumbs.clear();
    }
    pub fn filter(&mut self, filter: Filter) {
        self.filter = filter;
        self.revision = None;
        self.offset = 0;
        self.selected = 0;
    }
    pub fn update(&mut self, scene: &Scene, w: f32, h: f32) {
        if self.material_version != scene.materials_version() {
            self.material_version = scene.materials_version();
            self.invalidate();
        }
        if self.revision != Some(scene.inspection_revision()) {
            let term = self.query.to_lowercase();
            let old = self.items.get(self.selected).cloned();
            self.items.clear();
            for (kind, name) in [
                (Filter::Models, "model"),
                (Filter::Prefabs, "template"),
                (Filter::Materials, "material"),
            ] {
                if !matches!(self.filter, Filter::All) && kind != self.filter {
                    continue;
                }
                for (key, _) in scene.defs(name) {
                    if term.is_empty() || key.to_lowercase().contains(&term) {
                        self.items.push((kind, key.to_owned()));
                    }
                }
            }
            self.revision = Some(scene.inspection_revision());
            self.selected = old
                .and_then(|item| self.items.iter().position(|o| o == &item))
                .unwrap_or(0);
        }
        let available = (h - 55.).max(64.);
        let cols = (((w - 20.) / 111.).floor() as usize).max(1);
        self.rows = ((available / 102.).floor() as usize).max(1);
        self.height = (available / self.rows as f32).min(137.);
        if cols != self.columns {
            self.columns = cols;
            self.ensure_visible();
        }
        self.scroll(0);
        if h <= 0. || w <= 0. {
            return;
        }
        if self.thumbs.len() > 128 {
            self.thumbs.clear();
        }
        for (kind, name) in self
            .items
            .iter()
            .skip(self.offset * cols)
            .take(cols * self.rows)
        {
            if *kind == Filter::Models && !self.thumbs.contains_key(name) {
                self.thumbs
                    .insert(name.clone(), Thumbnail::new(scene, name));
            }
        }
    }
    pub fn scroll(&mut self, n: isize) {
        let end = self
            .items
            .len()
            .div_ceil(self.columns.max(1))
            .saturating_sub(self.rows);
        self.offset = self.offset.saturating_add_signed(n).min(end);
    }
    pub fn get(&self) -> Option<&(Filter, String)> {
        self.items.get(self.selected)
    }
    pub fn choose(&mut self, n: usize) {
        self.selected = n.min(self.items.len().saturating_sub(1));
        self.ensure_visible();
    }
    pub fn step(&mut self, n: isize) {
        self.choose(self.selected.saturating_add_signed(n));
    }
    pub fn find(&mut self, name: &str) -> bool {
        if let Some(i) = self
            .items
            .iter()
            .position(|(kind, key)| *kind == Filter::Models && key == name)
        {
            self.choose(i);
            true
        } else {
            false
        }
    }
    fn ensure_visible(&mut self) {
        let row = self.selected / self.columns.max(1);
        self.offset = self
            .offset
            .clamp((row + 1).saturating_sub(self.rows.max(1)), row);
    }
}

pub(super) fn draw(ui: &mut Ui, state: &State, scene: &Scene) {
    let gallery = &state.gallery;
    let w = ui.w;
    let focus = state.focus == Focus::Assets;
    ui.target(0., 0., w, ui.h, Action::Focus(Focus::Assets));
    ui.bar(focus);
    ui.box_at(0., 0., w, 1., EDGE);
    ui.icon(
        if gallery.filter == Filter::Materials {
            Icon::Grid
        } else {
            Icon::Folder
        },
        22.,
        20.,
        16.,
        if focus { ACCENT } else { MUTED },
    );
    ui.label(38., 20., 63., Sans, 18., "Assets", WHITE);
    let mut x = 109.;
    if w > 656. {
        for (filter, width) in [
            (Filter::All, 39.),
            (Filter::Models, 66.),
            (Filter::Prefabs, 69.),
            (Filter::Materials, 81.),
        ] {
            let active = filter == gallery.filter;
            let hover = ui.target(x, 6., width, 28., Action::Filter(filter));
            if active || hover {
                ui.box_at(x, 7., width, 26., if active { ACTIVE } else { HOVER });
            }
            ui.center(
                x,
                20.,
                width,
                Sans,
                16.,
                filter.label(),
                if active { ACCENT } else { TEXT },
            );
            x += width + 2.;
        }
    }
    let search_w = (w - 120. - x).min(240.);
    if search_w > 78. {
        ui.search(
            w - 110. - search_w,
            7.,
            search_w,
            "Search assets",
            &gallery.query,
            Prompt::Assets,
            state,
        );
    }
    if w > 190. {
        let hot = ui.target(w - 100., 5., 92., 30., Action::Import);
        ui.box_at(w - 100., 6., 91., 28., if hot { ACTIVE } else { HOVER });
        ui.icon(Icon::Import, w - 84., 20., 15., ACCENT);
        ui.label(w - 70., 20., 48., Sans, 16., "Import", TEXT);
        ui.center(w - 27., 20., 18., Mono, 14., "I", MUTED);
    }
    let columns = gallery.columns;
    let width = (w - 20.) / columns as f32;
    let h = gallery.height;
    let mut i = gallery.offset * columns;
    if gallery.items.is_empty() {
        ui.label(
            20.,
            ui.h * 0.5 + 16.,
            w - 40.,
            Sans,
            17.,
            "No matching assets",
            MUTED,
        );
    }
    for (idx, (kind, key)) in gallery
        .items
        .iter()
        .skip(i)
        .take(columns * gallery.rows)
        .enumerate()
    {
        let x = 10. + (idx % columns) as f32 * width;
        let y = 50. + (idx / columns) as f32 * h;
        let active = i == gallery.selected && focus;
        let hot = ui.target(x, y, width - 6., h - 5., Action::Asset(i));
        i += 1;
        let cx = x + width * 0.5 - 3.;
        let cy = y + (h - 31.) * 0.5;
        ui.box_at(
            x,
            y,
            width - 6.,
            h - 5.,
            if active {
                ACTIVE
            } else if hot {
                HOVER
            } else {
                BAR
            },
        );
        ui.box_at(
            x + 1.,
            y + 1.,
            width - 8.,
            h - 32.,
            if hot { EDGE } else { BASE },
        );
        if active {
            ui.border(x, y, width - 6., h - 5., ACCENT);
        }
        let height = (h - 40.).min(74.).min((width - 16.) * 0.76);
        match kind {
            Filter::Models => {
                if let Some(Some(t)) = gallery.thumbs.get(key) {
                    t.draw(ui, cx, cy, height);
                } else {
                    ui.icon(Icon::Cube, cx, cy, 24., MUTED);
                }
            }
            Filter::Prefabs => {
                for (dx, dy) in [(-9., 7.), (9., 7.), (0., -9.)] {
                    ui.icon(Icon::Cube, cx + dx, cy + dy, 18., ACCENT);
                }
            }
            Filter::Materials => {
                let id = scene.material(key).unwrap_or(0);
                let color = scene.materials().albedo(id);
                let edge = height.min(52.);
                ui.box_at(
                    cx - edge * 0.5,
                    cy - edge * 0.5,
                    edge,
                    edge,
                    thumbnail::albedo(color, 1.),
                );
                ui.box_at(
                    cx - edge * 0.5,
                    cy + edge * 0.25,
                    edge,
                    edge * 0.25,
                    thumbnail::albedo(color, 0.67),
                );
            }
            Filter::All => unreachable!(),
        }
        let name = key.rsplit('/').next().unwrap_or(key);
        ui.center(
            x + 3.,
            y + h - 18.,
            width - 12.,
            Mono,
            14.,
            name,
            if active { ACCENT } else { TEXT },
        );
    }
    ui.scroll(
        48.,
        ui.h - 55.,
        gallery.offset,
        gallery.items.len().div_ceil(columns),
        gallery.rows,
    );
}
