//! Virtualized asset tiles. Keep previews of recently visible models only.
use super::{
    draw::*,
    icons::Icon,
    thumbnail::{self, Thumbnail},
    Action, Focus, Prompt, State,
};
use std::collections::HashMap;
use voxel_scene::{import::MediaKind, Scene};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(super) enum Filter {
    #[default]
    All,
    Models,
    Prefabs,
    Rigs,
    Meshes,
    Sounds,
    Materials,
}
impl Filter {
    pub fn media(self) -> Option<MediaKind> {
        match self {
            Self::Meshes => Some(MediaKind::Mesh),
            Self::Sounds => Some(MediaKind::Sound),
            _ => None,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Models => "models",
            Self::Prefabs => "prefabs",
            Self::Rigs => "rigs",
            Self::Meshes => "meshes",
            Self::Sounds => "sounds",
            Self::Materials => "materials",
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
    reveal: Option<String>,
    revision: Option<u64>,
    material_version: u64,
    thumbs: HashMap<String, Option<Thumbnail>>,
    templates: HashMap<String, Option<Thumbnail>>,
    rigs: HashMap<String, Option<Thumbnail>>,
    pub media: super::media::Library,
    set: Option<(String, Vec<(String, voxel_engine::source::PrefabGrid)>)>,
}

impl Gallery {
    pub fn reveal(&mut self, name: &str) {
        self.query.clear();
        self.filter(Filter::Models);
        self.reveal = Some(name.into());
        self.thumbs.remove(name);
    }
    pub fn reveal_media(&mut self, kind: MediaKind, name: &str) {
        self.query.clear();
        self.filter(match kind {
            MediaKind::Mesh => Filter::Meshes,
            MediaKind::Sound => Filter::Sounds,
        });
        self.reveal = Some(name.into());
    }
    pub fn reveal_material(&mut self, name: &str) {
        self.query.clear();
        self.filter(Filter::Materials);
        self.invalidate();
        self.reveal = Some(name.into());
    }
    pub fn invalidate(&mut self) {
        self.revision = None;
        self.thumbs.clear();
        self.templates.clear();
        self.rigs.clear();
        self.media.clear();
    }
    pub fn in_set(&self) -> bool {
        self.set.is_some()
    }
    pub fn members(
        &mut self,
        name: String,
        members: Vec<(String, voxel_engine::source::PrefabGrid)>,
    ) {
        self.query.clear();
        self.filter(Filter::Models);
        self.set = Some((name, members));
    }
    pub fn search(&mut self, value: String) {
        self.query = value;
        self.revision = None;
        self.offset = 0;
        self.selected = 0;
    }
    pub fn filter(&mut self, filter: Filter) {
        self.filter = filter;
        self.set = None;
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
            if let Some((_, members)) = &self.set {
                for (key, _) in members {
                    if term.is_empty() || key.to_lowercase().contains(&term) {
                        self.items.push((Filter::Models, key.clone()));
                    }
                }
            } else {
                for (kind, name) in [
                    (Filter::Rigs, "rig"),
                    (Filter::Models, "model"),
                    (Filter::Prefabs, "template"),
                    (Filter::Meshes, "mesh"),
                    (Filter::Sounds, "sound"),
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
        if let Some(name) = self.reveal.take() {
            if self.filter == Filter::Materials {
                if let Some(i) = self.items.iter().position(|(_, n)| *n == name) {
                    self.choose(i);
                }
            } else {
                self.find(&name);
            }
        }
        self.scroll(0);
        if h <= 0. || w <= 0. {
            return;
        }
        self.media.shrink(cols * self.rows);
        if self.thumbs.len() + self.templates.len() + self.rigs.len() > 128 {
            self.thumbs.clear();
            self.templates.clear();
            self.rigs.clear();
        }
        for (kind, name) in self
            .items
            .iter()
            .skip(self.offset * cols)
            .take(cols * self.rows)
        {
            if *kind == Filter::Models && !self.thumbs.contains_key(name) {
                let thumb = if let Some((_, members)) = &self.set {
                    members
                        .iter()
                        .find(|(key, _)| key == name)
                        .and_then(|(_, grid)| Thumbnail::member(scene, name, *grid))
                } else {
                    Thumbnail::new(scene, name)
                };
                self.thumbs.insert(name.clone(), thumb);
            } else if *kind == Filter::Rigs && !self.rigs.contains_key(name) {
                self.rigs.insert(name.clone(), Thumbnail::rig(scene, name));
            } else if let Some(kind) = kind.media() {
                self.media.request(scene, kind, name);
            } else if *kind == Filter::Prefabs && !self.templates.contains_key(name) {
                self.templates
                    .insert(name.clone(), Thumbnail::template(scene, name));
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
            .position(|(kind, key)| *kind != Filter::Materials && key == name)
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

pub(super) fn draw(ui: &mut Ui, state: &State, scene: &Scene, selected: Option<voxel_scene::Id>) {
    let gallery = &state.gallery;
    let w = ui.w;
    let focus = state.focus == Focus::Assets;
    ui.target(0., 0., w, ui.h, Action::Focus(Focus::Assets));
    ui.bar(focus);
    ui.box_at(0., 0., w, 1., EDGE);
    ui.pane(
        focus,
        "^4",
        if gallery.filter == Filter::Materials {
            Icon::Grid
        } else {
            Icon::Folder
        },
        "assets",
        118.,
    );
    let mut x = 129.;
    if let Some((set, _)) = &gallery.set {
        let width = (w - 242.).clamp(60., 318.);
        let hot = ui.target(x, 6., width, 28., Action::Filter(Filter::Models));
        if hot {
            ui.box_at(x, 7., width, 26., HOVER);
        }
        ui.label(
            x + 6.,
            20.,
            width - 12.,
            Mono,
            15.,
            &format!("../  {set}/"),
            ACCENT,
        );
        x += width;
    } else if w > 656. {
        for (filter, width) in [
            (Filter::All, 42.),
            (Filter::Models, 66.),
            (Filter::Prefabs, 78.),
            (Filter::Materials, 93.),
            (Filter::Rigs, 49.),
            (Filter::Meshes, 68.),
            (Filter::Sounds, 68.),
        ] {
            if filter == Filter::Rigs && scene.defs("rig").next().is_none() {
                continue;
            }
            if (filter.media().is_some() || filter == Filter::Rigs) && w - x < width + 119. {
                continue;
            }
            let active = filter == gallery.filter;
            let hover = ui.target(x, 6., width, 28., Action::Filter(filter));
            if active || hover {
                ui.box_at(x, 7., width, 26., if active { ACTIVE } else { HOVER });
            }
            ui.center(
                x,
                20.,
                width,
                Mono,
                16.,
                filter.label(),
                if active { ACCENT } else { TEXT },
            );
            x += width + 2.;
        }
    }
    if w - x > 238.
        && selected
            .and_then(|id| super::timeline::kind(scene, id))
            .is_some()
    {
        let hot = ui.target(
            x,
            5.,
            119.,
            30.,
            Action::Timeline(super::timeline::Control::Open),
        );
        if hot {
            ui.box_at(x, 7., 119., 26., HOVER);
        }
        ui.icon(Icon::Walker, x + 13., 20., 15., PURPLE);
        ui.label(
            x + 26.,
            20.,
            70.,
            Mono,
            15.,
            "timeline",
            if hot { WHITE } else { PURPLE },
        );
        ui.label(x + 95., 20., 24., Mono, 13., "F8", MUTED);
        x += 123.;
    }
    let reimport = w - x > 380.
        && focus
        && gallery.get().is_some_and(|(k, n)| {
            k.media().is_some()
                || (*k == Filter::Models && scene.model_file(n).ok().flatten().is_some())
        });
    let add_material = !reimport && w - x > 208.;
    let right = if reimport || add_material { 216. } else { 110. };
    let changed = state.watch.count();
    if changed > 0 && w - right - x > 111. {
        let hot = ui.target(
            x,
            5.,
            108.,
            30.,
            Action::Sources(super::watch::Control::Open),
        );
        if hot {
            ui.box_at(x, 7., 108., 26., HOVER);
        }
        ui.center(
            x,
            20.,
            108.,
            Mono,
            15.,
            &format!("~ {changed} changed"),
            GOLD,
        );
        x += 111.;
    }
    let search_w = (w - right - 10. - x).min(240.);
    if search_w > 78. {
        ui.search(
            w - right - search_w,
            7.,
            search_w,
            "filter assets",
            &gallery.query,
            Prompt::Assets,
            state,
        );
    }
    if reimport {
        let hot = ui.target(w - 206., 5., 101., 30., Action::Reimport);
        ui.box_at(w - 206., 6., 101., 28., if hot { ACTIVE } else { HOVER });
        ui.label(w - 196., 20., 72., Mono, 16., "reimport", TEXT);
        ui.label(w - 127., 20., 16., Mono, 14., "R", MUTED);
    }
    if add_material {
        let hot = ui.target(
            w - 206.,
            5.,
            101.,
            30.,
            Action::Material(super::material::Control::New),
        );
        ui.box_at(w - 206., 6., 101., 28., if hot { ACTIVE } else { HOVER });
        ui.icon(Icon::Add, w - 192., 20., 14., ACCENT);
        ui.label(w - 180., 20., 62., Mono, 15., "paint", TEXT);
        ui.label(w - 124., 20., 17., Mono, 14., "M", MUTED);
    }
    if w > 190. {
        let hot = ui.target(w - 100., 5., 92., 30., Action::Import);
        ui.box_at(w - 100., 6., 91., 28., if hot { ACTIVE } else { HOVER });
        ui.icon(Icon::Import, w - 84., 20., 15., ACCENT);
        ui.label(w - 72., 20., 52., Mono, 15., "import", TEXT);
        ui.center(w - 23., 20., 18., Mono, 14., "I", MUTED);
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
            Mono,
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
            Filter::Rigs => {
                if let Some(Some(t)) = gallery.rigs.get(key) {
                    t.draw(ui, cx, cy, height);
                } else {
                    ui.icon(Icon::Walker, cx, cy, 24., MUTED);
                }
                ui.icon(Icon::Walker, x + 14., y + 13., 14., PURPLE);
            }
            Filter::Prefabs => {
                if let Some(Some(t)) = gallery.templates.get(key) {
                    t.draw(ui, cx, cy, height);
                } else {
                    for (dx, dy) in [(-9., 7.), (9., 7.), (0., -9.)] {
                        ui.icon(Icon::Cube, cx + dx, cy + dy, 18., ACCENT);
                    }
                }
                ui.icon(Icon::Cube, x + 12., y + 13., 12., ACCENT);
            }
            Filter::Materials => {
                ui.small_button(
                    x + width - 22.,
                    y + 15.,
                    Icon::Tune,
                    Action::Material(super::material::Control::Edit(i - 1)),
                );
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
            Filter::Meshes | Filter::Sounds => {
                let kind = kind.media().unwrap();
                gallery.media.draw(ui, kind, key, cx, cy, height);
                let (icon, color) = match kind {
                    MediaKind::Sound => (Icon::Sound, BLUE),
                    MediaKind::Mesh => (Icon::Walker, PURPLE),
                };
                ui.icon(icon, x + 13., y + 13., 14., color);
                if kind == MediaKind::Sound {
                    let playing = state.listening.as_ref() == Some(key);
                    ui.small_button(
                        x + width - 22.,
                        y + 15.,
                        if playing { Icon::Stop } else { Icon::Play },
                        Action::Listen(i - 1),
                    );
                }
            }
            Filter::All => unreachable!(),
        }
        if changed > 0 && gallery.set.is_none() {
            let kind = match kind {
                Filter::Models => "model",
                Filter::Meshes => "mesh",
                Filter::Sounds => "sound",
                _ => "",
            };
            if state.watch.changed(kind, key) {
                ui.box_at(x + 5., y + 4., 18., 18., BAR);
                ui.center(x + 5., y + 13., 18., Mono, 17., "~", GOLD);
            }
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

pub(super) fn import(ui: &mut Ui, input: &super::super::assets::Import, rebuilding: bool) {
    use winit::keyboard::KeyCode;
    let w = ui.w;
    if let Some(picker) = &input.picker {
        super::source::draw(ui, picker);
        return;
    }
    let busy = input.busy() || rebuilding;
    ui.bar(true);
    ui.icon(Icon::Import, 22., 20., 16., ACCENT);
    let label = if rebuilding {
        "Rebuilding world"
    } else if input.busy() {
        "Reading asset"
    } else if input.replacing().is_some() {
        "Reimport asset"
    } else {
        "Import asset"
    };
    ui.label(39., 20., w - 99., Mono, 18., label, WHITE);
    if let Some(name) = input.replacing() {
        ui.label(184., 20., w - 298., Mono, 14., name, ACCENT);
    }
    ui.small_button(
        w - 23.,
        20.,
        Icon::Close,
        Action::ImportKey(KeyCode::Escape),
    );

    let y = if ui.h >= 145. { 61. } else { 52. };
    let path_w = (w - if busy { 32. } else { 147. }).max(1.);
    if !busy {
        let x = w - 124.;
        let hot = ui.target(x, y - 14., 106., 29., Action::ImportKey(KeyCode::Tab));
        ui.box_at(x, y - 14., 106., 29., if hot { HOVER } else { ACTIVE });
        ui.center(
            x,
            y,
            106.,
            Mono,
            15.,
            "Browse Tab",
            if hot { WHITE } else { ACCENT },
        );
    }
    ui.box_at(14., y - 14., path_w, 29., BASE);
    ui.border(14., y - 14., path_w, 29., if busy { EDGE } else { ACCENT });
    if busy {
        ui.label(22., y, path_w - 12., Mono, 15., &input.path.text, MUTED);
    } else {
        ui.input_text(22., y, path_w - 12., &input.path, 15.);
        if input.path.text.is_empty() {
            ui.label(
                36.,
                y,
                path_w - 28.,
                Mono,
                14.,
                "Drop a VOX, OBJ, GLB, WAV or .import.ron file here, or paste a path",
                DIM,
            );
        }
    }
    let line = y + if ui.h > 159. { 42. } else { 34. };
    if !busy {
        if let Some(kind) = input.media() {
            ui.label(
                15.,
                line,
                w - 160.,
                Mono,
                15.,
                match kind {
                    MediaKind::Mesh => "GLB   Direct mesh with materials, skinning and clips",
                    MediaKind::Sound => "WAV   Spatial sound   16-bit PCM, mono or stereo",
                },
                PURPLE,
            );
        } else {
            if w > 525. {
                ui.label(15., line, 160., Mono, 15., "Fallback material", MUTED);
            }
            let x = if w > 525. { 182. } else { 14. };
            let len = (w - x - 153.).clamp(62., 190.);
            ui.box_at(x, line - 14., len, 28., BASE);
            for (p, txt, key) in [
                (x, "‹", KeyCode::ArrowLeft),
                (x + len - 24., "›", KeyCode::ArrowRight),
            ] {
                let hot = ui.target(p, line - 14., 24., 28., Action::ImportKey(key));
                ui.center(
                    p,
                    line,
                    24.,
                    Mono,
                    23.,
                    txt,
                    if hot { WHITE } else { ACCENT },
                );
            }
            ui.center(x + 24., line, len - 48., Mono, 15., input.fallback(), WHITE);
        }
        let hot = ui.target(
            w - 137.,
            line - 14.,
            119.,
            28.,
            Action::ImportKey(KeyCode::Enter),
        );
        ui.box_at(
            w - 137.,
            line - 14.,
            119.,
            28.,
            if hot { [145, 242, 207] } else { ACCENT },
        );
        ui.label(
            w - 125.,
            line,
            65.,
            Mono,
            16.,
            if input.replacing().is_some() {
                "Replace"
            } else {
                "Import"
            },
            BASE,
        );
        ui.label(w - 61., line, 42., Mono, 13., "Enter", BASE);
    } else {
        ui.label(
            15.,
            line,
            w - 38.,
            Mono,
            15.,
            "Working    Esc  Cancel",
            ACCENT,
        );
    }
    if ui.h > 155. {
        ui.label(
            15.,
            line + 36.,
            w - 35.,
            Mono,
            14.,
            "Paths are relative to the active layer. Use project:// for project files.",
            MUTED,
        );
    }
}
