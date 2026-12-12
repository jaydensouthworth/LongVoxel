//! Virtualized asset tiles. Keep previews of recently visible models only.
#[cfg(test)]
use super::thumbnail::Thumbnail;
use super::{
    asset_search::{Key, Query, Results},
    draw::*,
    icons::Icon,
    thumbnail, Action, Focus, Prompt, State,
};
use voxel_scene::{import::MediaKind, Scene};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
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
    pub fn definition(self) -> &'static str {
        match self {
            Self::All => "",
            Self::Models => "model",
            Self::Prefabs => "template",
            Self::Rigs => "rig",
            Self::Meshes => "mesh",
            Self::Sounds => "sound",
            Self::Materials => "material",
        }
    }
    pub fn aliases(self) -> &'static str {
        match self {
            Self::All => "",
            Self::Models => "model models voxel",
            Self::Prefabs => "prefab prefabs template",
            Self::Rigs => "rig rigs",
            Self::Meshes => "mesh meshes",
            Self::Sounds => "sound sounds audio",
            Self::Materials => "material materials",
        }
    }
    pub fn icon(self) -> (Icon, Color) {
        match self {
            Self::All => (Icon::Folder, TEXT),
            Self::Models => (Icon::Cube, BLUE),
            Self::Prefabs => (Icon::Layers, ACCENT),
            Self::Rigs => (Icon::Walker, PURPLE),
            Self::Meshes => (Icon::Group, BLUE),
            Self::Sounds => (Icon::Sound, GOLD),
            Self::Materials => (Icon::Grid, GOLD),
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

struct Entry {
    item: (Filter, String),
    owner: String,
    key: Key,
}

impl Entry {
    fn new(kind: Filter, name: &str, owner: String) -> Self {
        Self {
            item: (kind, name.to_owned()),
            key: Key::new(name, &owner),
            owner,
        }
    }
}

#[derive(Default)]
pub(super) struct Gallery {
    index: Vec<Entry>,
    results: Results,
    items: Vec<usize>,
    refilter: bool,
    pub restore: Option<(usize, usize)>,
    pub list: bool,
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
    pub tiles: thumbnail::Cache,
    pub media: super::media::Library,
    set: Option<(String, Vec<(String, voxel_engine::source::PrefabGrid)>)>,
}

impl Gallery {
    pub fn reveal(&mut self, name: &str) {
        self.query.clear();
        self.filter(Filter::Models);
        self.reveal = Some(name.into());
        self.tiles.remove_model(name);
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
        self.tiles.clear();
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
        self.revision = None;
    }
    pub fn search(&mut self, value: String) {
        self.query = value;
        self.refilter = true;
        self.offset = 0;
        self.selected = 0;
    }
    pub fn filter(&mut self, filter: Filter) {
        self.filter = filter;
        if self.set.take().is_some() {
            self.revision = None;
        }
        self.refilter = true;
        self.offset = 0;
        self.selected = 0;
    }
    pub fn update(&mut self, scene: &Scene, w: f32, h: f32) {
        if self.material_version != scene.materials_version() {
            self.material_version = scene.materials_version();
            self.invalidate();
        }
        let rebuild = self.revision != Some(scene.definitions_revision());
        if rebuild || self.refilter {
            let prior = if self.refilter {
                None
            } else {
                self.get().cloned()
            };
            if rebuild {
                self.index.clear();
                if let Some((set, members)) = &self.set {
                    self.index.extend(
                        members
                            .iter()
                            .map(|(name, _)| Entry::new(Filter::Models, name, set.clone())),
                    );
                } else {
                    let root = scene.root_file();
                    let base = root
                        .ancestors()
                        .find(|p| p.ends_with("assets"))
                        .or_else(|| root.parent());
                    for kind in [
                        Filter::Rigs,
                        Filter::Models,
                        Filter::Prefabs,
                        Filter::Meshes,
                        Filter::Sounds,
                        Filter::Materials,
                    ] {
                        let table = kind.definition();
                        for (key, _) in scene.defs(table) {
                            let source = scene.stage().def_defined_in(table, key).unwrap_or(root);
                            let path = base
                                .and_then(|base| source.strip_prefix(base).ok())
                                .unwrap_or(source);
                            self.index.push(Entry::new(
                                kind,
                                key,
                                path.to_string_lossy().into_owned(),
                            ));
                        }
                    }
                }
                self.revision = Some(scene.definitions_revision());
            }
            let query = Query::parse(&self.query);
            let filter = self.filter;
            self.results.collect(
                &mut self.items,
                self.index.iter().enumerate().filter_map(|(i, entry)| {
                    let kind = entry.item.0;
                    if filter != Filter::All && kind != filter {
                        return None;
                    }
                    query
                        .rank(&entry.key, kind.aliases(), "scene", false)
                        .map(|rank| (i, rank))
                }),
            );
            self.refilter = false;
            self.selected = prior
                .and_then(|item| self.items.iter().position(|&i| self.index[i].item == item))
                .unwrap_or(0);
            self.ensure_visible();
        }
        let available = (h - 55.).max(24.);
        let cols = if self.list {
            1
        } else {
            (((w - 20.) / 111.).floor() as usize).max(1)
        };
        let rows = ((available / if self.list { 25. } else { 102. }).floor() as usize).max(1);
        self.height = (available / rows as f32).min(if self.list { 29. } else { 137. });
        if cols != self.columns || rows != self.rows {
            self.rows = rows;
            self.columns = cols;
            self.ensure_visible();
        }
        if let Some((selection, offset)) = self.restore.take() {
            self.offset = offset;
            self.selected = selection.min(self.items.len().saturating_sub(1));
        }
        if let Some(name) = self.reveal.take() {
            if let Some(i) = self
                .items
                .iter()
                .position(|&i| self.index[i].item.1 == name)
            {
                self.choose(i);
            }
        }
        self.scroll(0);
        if h <= 0. || w <= 0. || self.list {
            return;
        }
        self.media.shrink(cols * self.rows);
        self.tiles.begin(scene);
        for (kind, name) in self
            .items
            .iter()
            .skip(self.offset * cols)
            .take(cols * self.rows)
            .map(|&i| &self.index[i].item)
        {
            if let Some(media) = kind.media() {
                self.media.request(scene, media, name);
            } else {
                self.tiles.request(scene, *kind, name);
            }
        }
        self.tiles.end(cols * self.rows);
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
        self.items.get(self.selected).map(|&i| &self.index[i].item)
    }
    pub fn choose(&mut self, n: usize) {
        self.selected = n.min(self.items.len().saturating_sub(1));
        self.ensure_visible();
    }
    pub fn page(&mut self, pages: isize) {
        let size = (self.rows.max(1) * self.columns.max(1)) as isize;
        self.step(pages.saturating_mul(size));
    }
    pub fn step(&mut self, n: isize) {
        self.choose(self.selected.saturating_add_signed(n));
    }
    pub fn find_exact(&mut self, filter: Filter, name: &str) -> bool {
        if let Some(i) = self.items.iter().position(|&i| {
            let entry = &self.index[i];
            entry.item.0 == filter && entry.item.1 == name
        }) {
            self.choose(i);
            true
        } else {
            false
        }
    }
    pub fn find(&mut self, name: &str) -> bool {
        if let Some(i) = self.items.iter().position(|&i| {
            self.index[i].item.0 != Filter::Materials && self.index[i].item.1 == name
        }) {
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
    let mut x = 123.;
    if w > 472. {
        let icon = if state.sizes.wide {
            Icon::Restore
        } else {
            Icon::Expand
        };
        ui.small_button(x + 14., 20., icon, Action::Wide);
        x += 34.;
    }
    if w > 389. {
        let hot = ui.target(
            x,
            5.,
            99.,
            30.,
            Action::Project(super::library::Control::Open),
        );
        if hot {
            ui.box_at(x, 6., 99., 28., HOVER);
        }
        ui.label(
            x + 8.,
            20.,
            67.,
            Mono,
            15.,
            "project",
            if hot { WHITE } else { BLUE },
        );
        ui.label(x + 81., 20., 15., Mono, 14., "P", DIM);
        x += 101.;
    }
    if w > 252. {
        let hot = ui.target(x, 5., 33., 30., Action::AssetList);
        if hot || gallery.list {
            ui.box_at(x, 6., 33., 28., if hot { HOVER } else { ACTIVE });
        }
        ui.icon(
            if gallery.list { Icon::Grid } else { Icon::List },
            x + 16.5,
            20.,
            16.,
            if hot || gallery.list { ACCENT } else { MUTED },
        );
        x += 39.;
    }
    if let Some((set, _)) = &gallery.set {
        let width = (w - x - 123.).clamp(38., 318.);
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
    } else if w - x > 743. {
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
    } else if w - x > 311. {
        let hot = ui.target(x, 5., 114., 30., Action::Menu(super::menu::Tab::Assets));
        if hot || gallery.filter != Filter::All {
            ui.box_at(x, 6., 114., 28., if hot { HOVER } else { ACTIVE });
        }
        ui.label(x + 8., 20., 88., Mono, 15., gallery.filter.label(), ACCENT);
        ui.icon(Icon::Down, x + 101., 20., 13., MUTED);
        x += 120.;
    }
    if w - x > 334.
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
    let add_material = !reimport && w - x > 351.;
    let right = if reimport || add_material { 216. } else { 110. };
    let changed = state.watch.count();
    if changed > 0 && w - right - x > 219. {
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
    if w - right - x > 245. {
        let count = gallery.items.len();
        let first = gallery.columns * gallery.offset;
        let last = first + gallery.columns * gallery.rows;
        let caption = if count == 0 {
            "0".to_string()
        } else if (first..last).contains(&gallery.selected) {
            format!("{}/{count}", gallery.selected + 1)
        } else {
            format!("@{}/{count}", first + 1)
        };
        let span = ui.width(Mono, 14., &caption) + 18.;
        let hot = count > 0 && ui.target(x, 6., span, 28., Action::InspectAsset(gallery.selected));
        ui.center(
            x,
            20.,
            span,
            Mono,
            14.,
            &caption,
            if hot { ACCENT } else { MUTED },
        );
        x += span;
    }
    let search_w = (w - right - 10. - x).min(340.);
    if search_w > 78. {
        ui.search(
            w - right - search_w,
            7.,
            search_w,
            if search_w > 216. {
                "name  t:type  path:"
            } else {
                "filter"
            },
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
    if gallery.list {
        list(ui, state);
        return;
    }
    for (idx, (kind, key)) in gallery
        .items
        .iter()
        .map(|&i| &gallery.index[i].item)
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
                if let Some(t) = gallery.tiles.get(Filter::Models, key) {
                    t.draw(ui, cx, cy, height);
                } else {
                    ui.icon(Icon::Cube, cx, cy, 24., MUTED);
                }
            }
            Filter::Rigs => {
                if let Some(t) = gallery.tiles.get(Filter::Rigs, key) {
                    t.draw(ui, cx, cy, height);
                } else {
                    ui.icon(Icon::Walker, cx, cy, 24., MUTED);
                }
                ui.icon(Icon::Walker, x + 14., y + 13., 14., PURPLE);
            }
            Filter::Prefabs => {
                if let Some(t) = gallery.tiles.get(Filter::Prefabs, key) {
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
        let name = ui.compact(name, width - 12., 14., false);
        ui.center(
            x + 3.,
            y + h - 18.,
            width - 12.,
            Mono,
            14.,
            &name,
            if active { ACCENT } else { TEXT },
        );
    }
    ui.rail(
        super::scroll::Pane::Assets,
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

fn list(ui: &mut Ui, state: &State) {
    let g = &state.gallery;
    let w = ui.w;
    let h = g.height;
    let right = w - 82.;
    let show_type = w > 422.;
    let show_source = w > 637.;
    let source = right - ((right - 40.) * 0.39).max(221.);
    let class = if show_source {
        source - 95.
    } else {
        right - 95.
    };
    let label_end = if show_type { class } else { right };
    for (row, &index) in g.items.iter().skip(g.offset).take(g.rows).enumerate() {
        let entry = &g.index[index];
        let (kind, name) = &entry.item;
        let (icon, tint) = kind.icon();
        let i = g.offset + row;
        let y = 48. + h * row as f32;
        let cy = y + h * 0.5;
        let active = g.selected == i;
        let hot = ui.target(5., y, right - 5., h, Action::InspectAsset(i));
        if hot || active {
            let focused = active && state.focus == Focus::Assets;
            ui.box_at(5., y, w - 15., h - 1., if focused { ACTIVE } else { HOVER });
            if active {
                ui.box_at(5., y, 2., h - 1., ACCENT);
            }
        } else if i % 2 == 1 {
            ui.box_at(5., y, w - 15., h - 1., BASE);
        }
        ui.icon(icon, 23., cy, 15., tint);
        let display = ui.compact(name, label_end - 48., 15., false);
        ui.label(
            40.,
            cy,
            label_end - 48.,
            Mono,
            15.,
            &display,
            if active { WHITE } else { TEXT },
        );
        if show_type {
            ui.label(
                class,
                cy,
                90.,
                Mono,
                14.,
                if *kind == Filter::Prefabs {
                    "prefab"
                } else {
                    kind.definition()
                },
                tint,
            );
        }
        if show_source {
            let path = ui.compact(&entry.owner, right - source - 8., 14., true);
            ui.label(source, cy, right - source - 8., Mono, 14., &path, MUTED);
        }
        let modified = state.watch.changed(kind.definition(), name);
        let action = if *kind == Filter::Materials {
            "paint"
        } else {
            "place"
        };
        let go = ui.target(right, y, 70., h, Action::Asset(i));
        if go {
            ui.box_at(right, y, 70., h - 1., ACTIVE);
        }
        if modified {
            ui.center(right - 14., cy, 14., Mono, 16., "~", GOLD);
        }
        ui.center(
            right,
            cy,
            70.,
            Mono,
            14.,
            action,
            if go || active || hot { ACCENT } else { MUTED },
        );
    }
    ui.rail(
        super::scroll::Pane::Assets,
        48.,
        ui.h - 55.,
        g.offset,
        g.items.len(),
        g.rows,
    );
}

#[cfg(test)]
mod profile {
    use super::*;
    use anyhow::Result;
    use std::{fmt::Write, fs, time::Instant};

    #[test]
    #[ignore = "repeatedly pages through a 20k-model scene"]
    fn large_gallery() -> Result<()> {
        let (root, scene, _, _, _) = super::super::workflow::starter("core:flat")?;
        let file = scene.root_file();
        let mut rows = String::from("\"model\": {\n");
        let material = scene.materials().name(1);
        assert!(!material.is_empty());
        for i in 0..20_000 {
            writeln!(
                rows,
                r#""kits:pillar_{i:05}": (from: Made(by: "core:box", with: (size: (8, {}, 8), material: {material:?}))),"#,
                32 + i % 24
            )?;
        }
        let data = fs::read_to_string(file)?.replacen("\"model\": {", &rows, 1);
        fs::write(file, data)?;
        let scene = Scene::read(file, scene.registry(), &Default::default())?;
        assert!(Thumbnail::new(&scene, "kits:pillar_00151").is_some());
        let mut gallery = Gallery::default();
        let now = Instant::now();
        gallery.update(&scene, 0., 0.);
        let initial = now.elapsed();
        assert!(gallery.items.len() >= 20_000);
        let now = Instant::now();
        gallery.update(&scene, 1920., 562.);
        let load = now.elapsed();
        let mut paging = Vec::new();
        for _ in 0..120 {
            let now = Instant::now();
            gallery.page(1);
            gallery.update(&scene, 1920., 562.);
            paging.push(now.elapsed());
        }
        paging.sort();
        assert!(gallery.selected >= 7000);
        let mut query = Vec::new();
        for _ in 0..5 {
            let text = "t:model kits:pillar_199";
            for i in (1..=text.len()).chain((0..text.len()).rev()) {
                let now = Instant::now();
                gallery.search(text[..i].to_owned());
                gallery.update(&scene, 1920., 562.);
                query.push(now.elapsed());
                if i == text.len() {
                    assert_eq!(gallery.items.len(), 100);
                }
            }
        }
        query.sort();
        eprintln!("gallery 20k / {} tiles / build {initial:?}, show {load:?}, page median {:?} p99 {:?}, filter median {:?} p99 {:?}",gallery.rows*gallery.columns,paging[60],paging[118],query[query.len()/2],query[query.len()*99/100]);
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
