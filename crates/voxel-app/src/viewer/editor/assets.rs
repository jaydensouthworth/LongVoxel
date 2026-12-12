//! Scene model palette and a true-voxel surface preview. A click authors one entity.
mod import;
mod media;
pub(super) mod source;
mod rig;
pub(super) use media::Media;
mod placement;
pub(super) use placement::{rotation, Placement, Snap};
pub(super) use import::{Import, Prepared};
use super::{
    area, ray, Bounds, Camera, Editor, Live, Panel, Rect, Scene, ACCENT, WIDTH,
};
use anyhow::{ensure, Context, Result};
use ash::vk;
use glam::DVec3;
use voxel_engine::source::PrefabGrid;
use voxel_scene::{
    file::Record,
    kinds::{LayerDef, LayerIs, Placed, PlacementBy, Transform},
    Change, Fields, IdText, Part,
};
use winit::keyboard::{KeyCode, ModifiersState};

const FIRST_ROW: f32 = 92.;
const ROW: f32 = 23.;
const ROWS: usize = 5;
pub(super) const PREVIEW_COLOR: [u8; 3] = [106, 232, 205];

#[derive(Clone, Copy, PartialEq)]
struct Query {
    cursor: [f64; 2],
    camera: DVec3,
    angles: [f32; 3],
    view: Rect,
    panel: Rect,
    revision: u64,
    bodies: usize,
}

#[derive(Clone, Copy)]
struct Preview {
    at: DVec3,
    bounds: Bounds,
}

pub(super) struct Palette {
    names: Vec<String>,
    pub(super) import: Option<Import>,
    members: Vec<(String, PrefabGrid)>,
    chosen: Option<(String, PrefabGrid)>,
    template: bool,
    pub(super) media: Option<Media>,
    pub(super) rig: Option<rig::RigAsset>,
    pub(super) placement: Placement,
    pub(super) ghost: Option<(u64, Option<voxel_engine::ghost::Volume>)>,
    revision: Option<std::path::PathBuf>,
    layers: Vec<String>,
    layer: usize,
    source: String,
    offset: usize,
    preview: Option<Preview>,
    queried: Option<Query>,
}
impl Palette {
    fn placement_layers(scene: &Scene) -> Result<Vec<String>> {
        Ok(scene
            .stage()
            .defs_of::<LayerDef>()?
            .into_iter()
            .filter_map(|(name, l)| {
                matches!(
                    l.is,
                    LayerIs::Placed {
                        by: PlacementBy::List,
                        ..
                    }
                )
                .then(|| name.to_owned())
            })
            .collect())
    }

    fn open(scene: &Scene) -> Result<Self> {
        // The picker needs names only. Decoding every generator or source
        // path here made even placing a single prefab scale with all models.
        let names = scene.defs("model").map(|(name, _)| name.to_owned()).collect();
        let layers = Self::placement_layers(scene)?;
        let layer = layers.len().saturating_sub(1);
        let target = &scene.stack().layers()[scene.stack().target()];
        let source = target
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        Ok(Self {
            names,
            import: None,
            members: vec![],
            chosen: None,
            template: false,
            media: None,
            rig: None,
            placement: Placement::default(),
            ghost: None,
            revision: None,
            layers,
            layer,
            source,
            offset: 0,
            preview: None,
            queried: None,
        })
    }
    fn count(&self) -> usize {
        if self.members.is_empty() {
            self.names.len()
        } else {
            self.members.len()
        }
    }
    fn scroll(&mut self, delta: isize) {
        self.offset = self
            .offset
            .saturating_add_signed(delta)
            .min(self.count().saturating_sub(1));
    }
    fn choose(&mut self, scene: &Scene, index: usize) -> Result<()> {
        if !self.members.is_empty() {
            self.chosen = self.members.get(index).cloned();
        } else if let Some(name) = self.names.get(index) {
            let mut members = scene.placement_models(name)?;
            ensure!(!members.is_empty(), "Model set {name} has no members");
            if members.len() == 1 {
                self.chosen = members.pop();
                self.revision = scene.model_file(name)?;
            } else {
                self.members = members;
                self.offset = 0;
            }
        }
        self.preview = None;
        self.queried = None;
        self.ghost = None;
        Ok(())
    }
    pub(super) fn clear_query(&mut self) {
        self.queried = None;
        self.preview = None;
    }
    pub(super) fn bounds(&self) -> Option<Bounds> {
        self.preview.map(|p| p.bounds)
    }

    pub(super) fn panel(&self, scale: f64, notice: Option<&str>, rebuilding: bool) -> Panel {
        if let Some(ui) = &self.import { return ui.panel(scale, notice, rebuilding); }
        let height = if self.layers.is_empty() {
            115
        } else if self.chosen.is_some() {
            108
        } else {
            220
        };
        let size = [WIDTH, height].map(|x| (x as f64 * scale).ceil() as u32);
        let mut panel = Panel {
            rgba: [25, 31, 37, 255u8].repeat((size[0] * size[1]) as usize),
            size,
            scale,
        };
        panel.text(15., 8., 17., "Assets", ACCENT);
        panel.text(95., 8., 14., "I  Import", PREVIEW_COLOR);
        panel.text(175., 8., 14., "R  Reimport", PREVIEW_COLOR);
        panel.text(284., 8., 14., "A  Close", [190, 205, 211]);
        if self.layers.is_empty() {
            panel.text(
                15.,
                33.,
                16.,
                "This scene needs a manual placement layer.",
                [234, 242, 240],
            );
            panel.text(15., 62., 16., "+ Create placement layer", PREVIEW_COLOR);
        } else if let Some((model, _)) = &self.chosen {
            panel.text(15., 32., 17., model, [239, 244, 242]);
            panel.text(
                15.,
                57.,
                15.,
                "Click a voxel surface to place. Esc cancels.",
                PREVIEW_COLOR,
            );
            panel.text(
                15.,
                81.,
                13.,
                &format!("Layer   {}", self.layers[self.layer]),
                [171, 188, 194],
            );
        } else {
            panel.text(
                15.,
                34.,
                14.,
                &format!(
                    "Layer   {}{}",
                    self.layers[self.layer],
                    if self.layers.len() > 1 { "   ›" } else { "" }
                ),
                PREVIEW_COLOR,
            );
            panel.text(
                15.,
                55.,
                13.,
                &format!("File   {}", self.source),
                [176, 191, 197],
            );
            panel.text(
                15.,
                74.,
                13.,
                if self.members.is_empty() {
                    "Models"
                } else {
                    "‹   Model set"
                },
                ACCENT,
            );
            if self.count() > ROWS {
                panel.text(229., 72., 14., "‹ Prev     Next ›", [196, 212, 218]);
            }
            if self.count() == 0 {
                panel.text(
                    15.,
                    FIRST_ROW,
                    15.,
                    "No model definitions in this scene.",
                    [196, 205, 209],
                );
            }
            for (i, index) in (self.offset..self.count()).take(ROWS).enumerate() {
                let name = if self.members.is_empty() {
                    &self.names[index]
                } else {
                    &self.members[index].0
                };
                panel.text(15., FIRST_ROW + i as f32 * ROW, 16., name, [242, 245, 243]);
            }
        }
        if let Some(note) = notice {
            panel.text(15., height as f32 - 18., 12., note, ACCENT);
        }
        panel
    }

    fn pose(
        &self,
        scene: &Scene,
        live: Option<&Live>,
        camera: &Camera,
        view: Rect,
        pixel: [f64; 2],
        plane: Option<voxel_engine::grid::Plane>,
    ) -> Result<Option<Preview>> {
        if !self.placing() {return Ok(None);}
        let Some(dir) = ray(camera, view, pixel) else {
            return Ok(None);
        };
        let Some(hit) = super::brush::visible_surface(scene, live, camera.pos, dir, plane)? else {
            return Ok(None);
        };
        let point=camera.pos + dir * hit.distance_m;
        let voxel=scene.frame().voxel_m;
        if let Some(media)=&self.media {
            return Ok(self.placement.on_box(media.bounds, voxel,point,dir,hit))
        }
        let (_,grid)=self.model().context("Choose an asset")?;
        Ok(self.placement.on_surface(grid,voxel,point,dir,hit))
    }
}

fn placement_layer(scene: &Scene) -> Result<(String, Change)> {
    let known = scene.stage().defs_of::<LayerDef>()?;
    let mut name = "placements".to_owned();
    for i in 2.. {
        if !known.iter().any(|(n, _)| *n == name) { break; }
        name = format!("placements-{i}");
    }
    let layer = LayerDef { is: LayerIs::Placed { models: vec![], by: PlacementBy::List } };
    let change = Change::Define {
        kind: LayerDef::NAME.into(), name: name.clone(), fields: Fields::of(&layer)?,
    };
    Ok((name, change))
}

impl Editor {
    pub(super) fn dock_asset(&mut self, scene: &Scene, name: &str) -> Result<()> {
        let mut p = Palette::open(scene)?;
        if let Some(index) = p.names.iter().position(|n| n == name) {
            p.offset = index;
            p.choose(scene, index)?;
        } else {
            let base = name.rmatch_indices('/').map(|(i,_)| &name[..i])
                .find(|base| p.names.iter().any(|n| n == base)).context("Missing model")?;
            p.chosen = Some(scene.placement_models(base)?.into_iter()
                .find(|(n,_)| n == name).context("Missing model member")?);
        }
        self.arm_palette(p);
        Ok(())
    }

    pub(super) fn dock_members(&mut self) -> Option<Vec<(String, PrefabGrid)>> {
        let palette = self.palette.as_mut()?;
        (!palette.members.is_empty()).then(|| std::mem::take(&mut palette.members))
    }

    pub(super) fn dock_template(&mut self, scene: &Scene, name: &str) -> Result<()> {
        let mut p = Palette::open(scene)?;
        p.template = true;
        p.chosen = Some((name.into(), scene.template_grid(name)?.unwrap_or(PrefabGrid {
            size: [1; 3], block: scene.frame().block, pivot: [0.; 3]
        })));
        self.arm_palette(p);
        Ok(())
    }

    fn arm_palette(&mut self, p: Palette) {
        self.cancel_drag();
        self.close_brush();
        self.browser = None;
        self.palette = Some(p);
        self.picture = None;
    }

    pub(super) fn importing(&self) -> bool {
        self.palette.as_ref().is_some_and(|p| p.import.is_some())
    }

    pub(super) fn dock_placing(&self) -> bool {
        self.palette.as_ref().is_some_and(|p| p.import.is_some() || (p.placing() && !self.rebuilding()))
    }

    pub(super) fn toggle_assets(&mut self, scene: &Scene) -> Result<()> {
        if self.palette.is_some() {
            self.palette = None;
        } else {
            self.cancel_drag();
            self.close_brush();
            self.browser = None;
            self.palette = Some(Palette::open(scene)?);
        }
        self.status(None);
        Ok(())
    }
    pub fn cancel_assets(&mut self) -> bool {
        if self.palette.take().is_none() {
            return false;
        }
        self.status(None);
        self.invalidate_asset_inspector();
        true
    }
    pub fn scroll_assets(&mut self, lines: isize) {
        if let Some(p) = &mut self.palette {
            if p.chosen.is_none() {
                p.scroll(lines);
                self.picture = None;
            }
        }
    }
    pub(super) fn asset_key(
        &mut self,
        scene: &mut Scene,
        code: KeyCode,
        mods: ModifiersState,
    ) -> Result<Option<bool>> {
        if !self.active {
            return Ok(None);
        }
        if code == KeyCode::KeyA && mods.is_empty() {
            if self.docked() { return Ok(Some(false)); }
            self.toggle_assets(scene)?;
            return Ok(Some(false));
        }
        let Some(p) = &mut self.palette else {
            return Ok(None);
        };
        if matches!(code, KeyCode::KeyI | KeyCode::KeyR) && mods.is_empty() {
            p.import = Some(if code == KeyCode::KeyR {
                ensure!(p.members.is_empty(), "select a file model to reimport");
                let name = p.chosen.as_ref().map(|(key, _)| key)
                    .or_else(|| p.names.get(p.offset)).context("select a model to reimport")?;
                import::Import::reimport(scene, name)?
            } else {
                import::Import::new(scene)
            });
            p.clear_query();
            self.status(None);
            return Ok(Some(false));
        }
        if mods.control_key() {
            return Ok(None);
        }
        if p.chosen.is_none() {
            match code {
                KeyCode::ArrowDown => p.scroll(1),
                KeyCode::ArrowUp => p.scroll(-1),
                KeyCode::PageDown => p.scroll(ROWS as isize),
                KeyCode::PageUp => p.scroll(-(ROWS as isize)),
                KeyCode::Enter if !p.layers.is_empty() => p.choose(scene, p.offset)?,
                _ => {}
            }
            self.picture = None;
        }
        Ok(Some(false))
    }

    pub fn update_asset_preview(
        &mut self,
        scene: &Scene,
        live: Option<&Live>,
        camera: &Camera,
        shown: vk::Rect2D,
    ) -> Result<()> {
        let plane = self.work_plane();
        let Some(p) = &mut self.palette else {
            return Ok(());
        };
        if p.import.is_some() { return Ok(()); }
        let (true, Some(panel), Some(cursor)) = (p.placing(), &self.picture, self.cursor) else {
            p.clear_query();
            return Ok(());
        };
        let view = area(shown);
        let panel = panel.rect(view);
        let key = Query {
            cursor,
            camera: camera.pos,
            angles: [camera.yaw, camera.pitch, camera.fov_y],
            view,
            panel,
            revision: scene.voxels()?.revision(),
            bodies: live.map_or(0, Live::editor_snapshot_id),
        };
        if p.queried == Some(key) {
            return Ok(());
        }
        p.preview = if panel.holds(cursor) {
            None
        } else {
            p.pose(scene, live, camera, view, cursor, plane)?
        };
        p.queried = Some(key);
        Ok(())
    }

    pub fn rebuild_cancel_hit(&self, shown: vk::Rect2D) -> bool {
        let (Some(cursor), Some(picture)) = (self.cursor, self.picture.as_ref()) else { return false };
        let panel = picture.rect(area(shown));
        self.palette.as_ref().is_some_and(|p| p.import.is_some())
            && panel.holds(cursor)
            && (cursor[0] - f64::from(panel.x)) / picture.scale >= 247.
            && (cursor[1] - f64::from(panel.y)) / picture.scale < 30.
    }

    /// Returns Some when the palette has consumed the click. A successful placement is one history item.
    pub fn asset_click(
        &mut self,
        scene: &mut Scene,
        live: Option<&Live>,
        camera: &Camera,
        shown: vk::Rect2D,
    ) -> Result<Option<bool>> {
        let plane = self.work_plane();
        if !self.active {
            return Ok(None);
        }
        let (Some(cursor), Some(picture)) = (self.cursor, self.picture.as_ref()) else {
            return Ok(None);
        };
        let view = area(shown);
        let panel = picture.rect(view);
        if panel.holds(cursor) {
            let x = (cursor[0] - f64::from(panel.x)) / picture.scale;
            let y = (cursor[1] - f64::from(panel.y)) / picture.scale;
            if self.palette.is_none() {
                if (150.0..176.0).contains(&y) && x < 310. {
                    self.set_tool(if x < 106. {
                        super::handles::Tool::Move
                    } else if x < 213. {
                        super::handles::Tool::Rotate
                    } else {
                        super::handles::Tool::Scale
                    });
                } else if (83.0..167.0).contains(&x) && y < 29. {
                    self.toggle_assets(scene)?;
                }
                return Ok(Some(false));
            }
            if self.palette.as_ref().is_some_and(|p| p.import.is_some()) {
                let key = if y < 30. && x >= 247. { Some(KeyCode::Escape) }
                    else if (78.0..108.0).contains(&y) { Some(if x < 155. { KeyCode::ArrowLeft } else { KeyCode::ArrowRight }) }
                    else if (108.0..142.0).contains(&y) { Some(KeyCode::Enter) } else { None };
                if let Some(key) = key {
                    return self.import_key(scene, key, None, ModifiersState::empty()).transpose();
                }
                return Ok(Some(false));
            }
            if (85.0..273.0).contains(&x) && y < 29. {
                let code = if x < 167. { KeyCode::KeyI } else { KeyCode::KeyR };
                return self.asset_key(scene, code, ModifiersState::empty());
            }
            if x >= 273. && y < 29. {
                self.cancel_assets();
                return Ok(Some(false));
            }
            let p = self.palette.as_mut().unwrap();
            if p.layers.is_empty() {
                if (55.0..86.0).contains(&y) {
                    self.apply_edit(scene, placement_layer(scene)?.1)?;
                    let chosen = self.palette.as_ref().and_then(|p| p.chosen.clone());
                    self.refresh_asset_layers(scene)?;
                    let palette = self.palette.as_mut().unwrap();
                    palette.revision = chosen.as_ref().and_then(|(name, _)| scene.model_file(name).ok().flatten());
                    palette.chosen = chosen;
                    return Ok(Some(true));
                }
                return Ok(Some(false));
            }
            if p.chosen.is_none() {
                if (29.0..55.0).contains(&y) {
                    p.layer = (p.layer + 1) % p.layers.len();
                } else if (68.0..f64::from(FIRST_ROW)).contains(&y) {
                    if x < 185. && !p.members.is_empty() {
                        p.members.clear();
                        p.offset = 0;
                    } else if p.count() > ROWS && x >= 215. {
                        p.scroll(if x < 287. {
                            -(ROWS as isize)
                        } else {
                            ROWS as isize
                        });
                    }
                } else if y >= f64::from(FIRST_ROW) {
                    let row = ((y - f64::from(FIRST_ROW)) / f64::from(ROW)).floor() as usize;
                    if row < ROWS {
                        p.choose(scene, p.offset + row)?;
                    }
                }
                self.status(None);
            }
            return Ok(Some(false));
        }
        let Some(p) = &self.palette else {
            return Ok(None);
        };
        if !view.holds(cursor) {
            return Ok(Some(false));
        }
        if p.import.is_some() || (p.layers.is_empty() && !self.docked()) { return Ok(Some(false)); }
        if !p.placing() { return Ok(Some(false)); }
        let Some(preview) = p.pose(scene, live, camera, view, cursor, plane)? else {
            return Ok(Some(false));
        };
        self.commit_placement(scene, preview.at, None)?;
        Ok(Some(true))
    }

    pub(super) fn commit_placement(
        &mut self,
        scene: &mut Scene,
        at: DVec3,
        parent: Option<voxel_scene::Id>,
    ) -> Result<()> {
        let p = self.palette.as_ref().context("Choose a model")?;
        let settings = p.placement;
        let transform = Transform {
            at: at.into(),
            rot: rotation(settings.angles),
            scale: settings.scale,
        };
        let (change, id) = if p.template {
            scene.instantiate(p.model().context("Choose a prefab")?.0, parent, transform)?
        } else {
            let text = IdText::mint();
            let base = |name: &str| Record::new(&text.0, name).with(&transform);
            let mut define = None;
            let mut record = if let Some(rig) = &p.rig {
                ensure!(settings.scale == 1., "Rig placement needs unit scale");
                if let Some(id) = parent {
                    let row = scene.row_of(id).context("Missing parent")?;
                    ensure!(
                        (scene.stage().placed(row).scale - 1.).abs() < 1e-6,
                        "Rig parent needs unit scale"
                    );
                }
                let name = if rig.group.is_some() {
                    format!("{} formation", rig.name())
                } else {
                    rig.name().to_owned()
                };
                rig.apply(base(&name)?)?
            } else if let Some(media) = &p.media {
                ensure!(
                    scene.media_file(media.kind, &media.name)? == media.file,
                    "Asset changed. Choose it again"
                );
                media.apply(base(&media.name)?)?
            } else {
                let model = p.model().context("Choose a model")?.0;
                let layer = match p.layers.get(p.layer) {
                    Some(layer) => layer.clone(),
                    None => {
                        let (name, change) = placement_layer(scene)?;
                        define = Some(change);
                        name
                    }
                };
                base(model)?.with(&Placed {
                    model: model.to_owned(),
                    layer,
                })?
            };
            record.parent = parent
                .map(|id| scene.id_text(id).cloned().context("Missing parent"))
                .transpose()?;
            let add = Change::Add(record);
            let change = match define {
                Some(layer) => Change::Group(vec![layer, add]),
                None => add,
            };
            (change, text.id()?)
        };
        self.apply_and_select(scene, change, Some(id))?;
        if settings.repeat {
            let layers = Palette::placement_layers(scene)?;
            if let Some(p) = &mut self.palette {
                p.layers = layers;
                // A placement changed the scene revision, but not its
                // source model or palette. Keep the prepared preview.
                if let Some((version, _)) = &mut p.ghost {
                    *version = scene.inspection_revision();
                }
                p.clear_query();
            }
            self.status(Some("Click to place another   Esc  Finish".into()));
        } else {
            self.palette = None;
            self.status(None);
        }
        Ok(())
    }

    pub(super) fn refresh_asset_layers(&mut self, scene: &Scene) -> Result<()> {
        if let Some(palette) = &mut self.palette {
            let current = Palette::open(scene)?;
            let changed_media=palette.media.as_ref().is_some_and(|m|scene.media_file(m.kind,&m.name).ok().as_ref()!=Some(&m.file));
            if changed_media && self.studio.mounted {
                self.palette=None;
                self.picture=None;
            } else if current.layers != palette.layers || current.names != palette.names || changed_media {
                self.palette = Some(current);
                self.picture = None;
            } else if let (Some((name, _)), Some(path)) = (&palette.chosen, &palette.revision) {
                // Undo/redo can change the grid and pivot under a stable name.
                if scene.model_file(name)?.as_ref() != Some(path) {
                    let index = current.names.iter().position(|s| s == name).context("missing selection")?;
                    palette.choose(scene, index)?;
                    self.picture = None;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use voxel_scene::{Overrides, Project, Registry};

    const SCALE: f64 = 1.5;
    fn shown() -> vk::Rect2D {
        vk::Rect2D {
            offset: vk::Offset2D { x: 0, y: 150 },
            extent: vk::Extent2D {
                width: 1600,
                height: 900,
            },
        }
    }
    fn camera() -> Camera {
        Camera {
            pos: DVec3::new(490., 38., 490.),
            yaw: 0.,
            pitch: -1.3,
            fov_y: 60f32.to_radians(),
        }
    }
    fn panel_click(e: &mut Editor, s: &mut Scene, x: f64, y: f64) -> Result<Option<bool>> {
        e.update_scale(SCALE);
        let panel = e.picture.as_ref().unwrap().rect(area(shown()));
        e.move_pointer([
            f64::from(panel.x) + x * SCALE,
            f64::from(panel.y) + y * SCALE,
        ]);
        e.asset_click(s, None, &camera(), shown())
    }
    fn choose(e: &mut Editor, s: &mut Scene, model: &str) -> Result<()> {
        assert_eq!(panel_click(e, s, 102., 15.)?, Some(false));
        let p = e.palette.as_ref().unwrap();
        let i = p.names.iter().position(|n| n == model).unwrap();
        assert_eq!(
            panel_click(e, s, 22., f64::from(FIRST_ROW + ROW * i as f32) + 4.)?,
            Some(false)
        );
        assert_eq!(
            e.palette.as_ref().unwrap().chosen.as_ref().unwrap().0,
            model
        );
        e.update_scale(SCALE);
        Ok(())
    }
    fn preview(e: &mut Editor, scene: &Scene) -> Result<Preview> {
        e.move_pointer([800., 600.]);
        e.update_asset_preview(scene, None, &camera(), shown())?;
        e.palette
            .as_ref()
            .unwrap()
            .preview
            .context("missing ground preview")
    }
    #[test]
    fn imported_models_place_on_clicked_surface_with_cancel_layer_history_and_reopen() -> Result<()>
    {
        let root = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
        for (fixture, model, original) in [
            ("yard-import", "yard:arch", "imported.arch"),
            ("yard-mesh", "yard:buttress", "imported.buttress"),
        ] {
            let dir =
                std::env::temp_dir().join(format!("lv-placement-{fixture}-{}", std::process::id()));
            std::fs::create_dir_all(&dir)?;
            let base = root.scene(fixture).canonicalize()?;
            let middle = dir.join("author.layer.ron");
            let entry = dir.join("test.scene.ron");
            std::fs::write(
                &middle,
                format!(r#"(format:1,name:"author",role:Layer,layers:[File({base:?})])"#),
            )?;
            let root_text =
                r#"(format:1,name:"placement",role:Scene,layers:[File("author.layer.ron")])"#;
            std::fs::write(&entry, root_text)?;
            let open = || Scene::read(&entry, &Registry::core(), &Overrides::default());
            let mut scene = open()?;
            let middle_index = scene
                .stack()
                .layers()
                .iter()
                .position(|l| l.path == middle)
                .unwrap();
            scene.set_target(middle_index)?;
            let orig = scene.id(original).unwrap();
            let original_bounds = scene.placed_bounds(orig)?;
            let before = scene.stage().entities().len();
            let mut e = Editor::default();
            e.toggle(true);
            choose(&mut e, &mut scene, model)?;
            let grid = e.palette.as_ref().unwrap().chosen.as_ref().unwrap().1;
            let ghost = preview(&mut e, &scene)?;
            assert_eq!(ghost.bounds.lo[1], 32.);
            let v = scene.frame().voxel_m;
            assert!(ghost.at.abs_diff_eq(
                DVec3::from(ghost.bounds.lo) + DVec3::from(grid.pivot) * v,
                1e-9
            ));
            assert_eq!(
                DVec3::from(ghost.bounds.hi) - DVec3::from(ghost.bounds.lo),
                DVec3::from(grid.size.map(f64::from)) * v
            );
            assert_eq!(scene.stage().entities().len(), before);
            e.move_pointer([800., 5.]);
            e.update_asset_preview(&scene, None, &camera(), shown())?;
            assert!(e.palette.as_ref().unwrap().preview.is_none());
            assert_eq!(
                e.asset_click(&mut scene, None, &camera(), shown())?,
                Some(false)
            );
            assert!(e.cancel_assets());
            assert_eq!(scene.stage().entities().len(), before);
            choose(&mut e, &mut scene, model)?;
            preview(&mut e, &scene)?;
            assert_eq!(
                e.asset_click(&mut scene, None, &camera(), shown())?,
                Some(true)
            );
            let id = e.selected_id().unwrap();
            let text = scene.id_text(id).unwrap().0.clone();
            assert!(text.starts_with('#'));
            assert_eq!(scene.stage().entities().len(), before + 1);
            assert_eq!(scene.placed_bounds(id)?, Some(ghost.bounds));
            assert_eq!(scene.placed_bounds(orig)?, original_bounds);
            let row = scene.stage().row(&text).unwrap();
            assert_eq!(scene.stage().placed(row).at, ghost.at.to_array());
            let row = &scene.stage().entities()[row];
            let placed = scene.stage().part::<Placed>(row)?.unwrap();
            assert_eq!(placed.model, model);
            assert_eq!(placed.layer, "props");
            let ctrl = ModifiersState::CONTROL;
            e.key(&mut scene, KeyCode::KeyS, ctrl)?;
            let saved = std::fs::read(&middle)?;
            assert_eq!(std::fs::read_to_string(&entry)?, root_text);
            let reopened = open()?;
            assert_eq!(reopened.id(&text), Some(id));
            assert_eq!(reopened.placed_bounds(id)?, Some(ghost.bounds));
            scene.set_target(scene.stack().layers().len() - 1)?;
            assert!(e.key(&mut scene, KeyCode::KeyZ, ctrl)?);
            assert!(scene.stage().row(&text).is_none());
            assert!(scene.placed_bounds(id)?.is_none());
            assert_eq!(scene.placed_bounds(orig)?, original_bounds);
            assert!(!e.key(&mut scene, KeyCode::KeyZ, ctrl)?);
            assert!(e.key(&mut scene, KeyCode::KeyY, ctrl)?);
            assert_eq!(scene.id(&text), Some(id));
            assert_eq!(scene.placed_bounds(id)?, Some(ghost.bounds));
            e.key(&mut scene, KeyCode::KeyS, ctrl)?;
            assert_eq!(std::fs::read(&middle)?, saved);
            std::fs::remove_dir_all(dir)?;
        }
        Ok(())
    }
    #[test]
    fn preview_meets_each_voxel_face_and_uses_clicked_side_of_an_edge() {
        let size = [4, 7, 9];
        let grid = PrefabGrid {
            size,
            block: 16,
            pivot: [-2., 5.5, 3.],
        };
        let voxel = 0.25;
        for a in 0..3 {
            for sign in [-1, 1] {
                let mut normal = [0i8; 3];
                normal[a] = sign;
                let cell = [-19997, -123, 50001];
                let mut point = DVec3::from(cell.map(|value| value as f64)) + DVec3::splat(0.5);
                point[a] = cell[a] as f64 + if sign > 0 { 1. } else { 0. };
                let dir = -DVec3::from(normal.map(f64::from));
                let hit = voxel_engine::ray::VoxelHit {
                    voxel: cell,
                    distance_m: 1.,
                    exit_m: 1.25,
                    entry_normal: normal,
                    value: (),
                };
                let p = Placement::default().on_surface(grid, voxel, point * voxel, dir, hit).unwrap();
                let face = if sign > 0 {
                    p.bounds.lo[a]
                } else {
                    p.bounds.hi[a]
                };
                assert_eq!(face, point[a] * voxel);
                assert_eq!(
                    p.at,
                    DVec3::from(p.bounds.lo) + DVec3::from(grid.pivot) * voxel
                );
                let mut tied = hit;
                tied.entry_normal[(a + 1) % 3] = 1;
                assert_eq!(
                    Placement::default().on_surface(grid, voxel, point * voxel, dir, tied)
                        .unwrap()
                        .bounds,
                    p.bounds
                );
                let mut inside = hit;
                inside.entry_normal = [0; 3];
                assert!(Placement::default().on_surface(grid, voxel, point * voxel, dir, inside).is_none());
            }
        }
    }

    #[test]
    fn alpine_model_sets_offer_individual_members_and_multiple_manual_layers() -> Result<()> {
        let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
        let base = project.scene("alpine").canonicalize()?;
        let file = std::env::temp_dir().join(format!(
            "lv-placement-modelset-{}.scene.ron",
            std::process::id()
        ));
        std::fs::write(
            &file,
            format!(
                r#"(format:1,name:"alpine models",role:Scene,layers:[File({base:?})],
            defs:{{"layer":{{"back":(is:Placed(by:List)),"front":(is:Placed(by:List))}}}})"#
            ),
        )?;
        let mut registry = Registry::core();
        alpine::register(&mut registry);
        let mut scene = Scene::read(&file, &registry, &Overrides::default())?;
        let mut e = Editor::default();
        e.toggle(true);
        e.key(&mut scene, KeyCode::KeyA, ModifiersState::empty())?;
        assert_eq!(e.palette.as_ref().unwrap().layers, ["back", "front"]);
        assert_eq!(panel_click(&mut e, &mut scene, 80., 40.)?, Some(false));
        assert_eq!(e.palette.as_ref().unwrap().layer, 0);
        let p = e.palette.as_ref().unwrap();
        let i = p.names.iter().position(|n| n == "alpine:boulder").unwrap();
        assert_eq!(
            panel_click(
                &mut e,
                &mut scene,
                50.,
                f64::from(FIRST_ROW + ROW * i as f32) + 5.
            )?,
            Some(false)
        );
        let p = e.palette.as_ref().unwrap();
        assert!(p.chosen.is_none());
        assert_eq!(p.members.len(), 5);
        let member = p.members[3].clone();
        assert!(member.0.starts_with("alpine:boulder/"));
        assert_eq!(
            panel_click(
                &mut e,
                &mut scene,
                50.,
                f64::from(FIRST_ROW + 3. * ROW) + 5.
            )?,
            Some(false)
        );
        assert_eq!(e.palette.as_ref().unwrap().chosen.as_ref(), Some(&member));
        std::fs::remove_file(file)?;
        Ok(())
    }

    #[test]
    fn first_manual_layer_places_live_and_can_be_undone_and_reopened() -> Result<()> {
        let file = std::env::temp_dir().join(format!(
            "lv-placements-first-{}.scene.ron",
            std::process::id()
        ));
        std::fs::write(
            &file,
            r#"(format:1,name:"flat",role:Scene,defs:{
            "world":{"main":(voxel_m:0.0625,depth:7)},
            "material":{"stone":(id:1,look:Hard(albedo:(0.3,0.3,0.3)))},
            "model":{"box":(from:Made(by:"core:box",with:(size:(4,5,6),material:"stone")))},
            "layer":{"ground":(is:Generator(kind:"core:flat",with:(top_m:32.0,surface:"stone",depth_m:1.0,under:"stone")))}
        },entities:[(id:"start",parts:{"Transform":(at:(490.0,38.0,490.0)),"View":(fov_deg:60.0),"Spawn":()})])"#,
        )?;
        let open = || Scene::read(&file, &Registry::core(), &Overrides::default());
        // The docked browser creates the first placements layer together
        // with the object. A single undo must remove both.
        {
            let mut s = open()?;
            let mut e = Editor::default();
            e.toggle(true);
            e.mount(&s, None)?;
            e.dock_asset(&s, "box")?;
            e.cursor = Some([800., 600.]);
            e.update_scale(SCALE);
            assert_eq!(e.asset_click(&mut s, None, &camera(), shown())?, Some(true));
            let id = e.selected_id().unwrap();
            assert_eq!(s.typed::<Placed>(id).unwrap().layer, "placements");
            assert!(e.key(&mut s, KeyCode::KeyZ, ModifiersState::CONTROL)?);
            assert!(s.row_of(id).is_none() && Palette::open(&s)?.layers.is_empty());
            assert!(e.key(&mut s, KeyCode::KeyY, ModifiersState::CONTROL)?);
            assert_eq!(e.selected_id(), Some(id));
            assert!(s.placed_bounds(id)?.is_some());
        }
        let mut scene = open()?;
        let mut e = Editor::default();
        e.toggle(true);
        assert_eq!(panel_click(&mut e, &mut scene, 102., 15.)?, Some(false));
        assert!(e.palette.as_ref().unwrap().layers.is_empty());
        assert_eq!(panel_click(&mut e, &mut scene, 25., 67.)?, Some(true));
        assert_eq!(e.palette.as_ref().unwrap().layers, ["placements"]);
        assert!(!scene.drain().contains(&voxel_scene::Cost::World));
        let ctrl = ModifiersState::CONTROL;
        e.update_scale(SCALE);
        assert_eq!(panel_click(&mut e, &mut scene, 58., 100.)?, Some(false));
        e.update_scale(SCALE);
        let ghost = preview(&mut e, &scene)?;
        assert_eq!(
            e.asset_click(&mut scene, None, &camera(), shown())?,
            Some(true)
        );
        let id = e.selected_id().unwrap();
        let text = scene.id_text(id).unwrap().0.clone();
        assert_eq!(scene.placed_bounds(id)?, Some(ghost.bounds));
        assert!(e.key(&mut scene, KeyCode::KeyZ, ctrl)?);
        assert!(e.key(&mut scene, KeyCode::KeyZ, ctrl)?);
        assert!(scene.placed_bounds(id)?.is_none());
        assert!(e.key(&mut scene, KeyCode::KeyY, ctrl)?);
        assert!(e.key(&mut scene, KeyCode::KeyY, ctrl)?);
        assert_eq!(scene.placed_bounds(id)?, Some(ghost.bounds));
        e.key(&mut scene, KeyCode::KeyS, ctrl)?;
        let reopened = open()?;
        assert_eq!(reopened.id(&text), Some(id));
        assert_eq!(reopened.placed_bounds(id)?, Some(ghost.bounds));
        std::fs::remove_file(file)?;
        Ok(())
    }
}
