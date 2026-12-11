//! Face-aligned integer voxel stamps in the authored edit store.
use super::{area, ray, Bounds, Camera, Editor, Live, Panel, Rect, Scene, ACCENT, SELECT_M, WIDTH};
use anyhow::Result;
use ash::vk;
use glam::DVec3;
use voxel_engine::{edit::Shape, ray::VoxelHit};
use voxel_scene::Change;

const SIZES: [i64; 4] = [1, 3, 7, 15];
const ADD: [u8; 3] = [106, 232, 205];
const CARVE: [u8; 3] = [252, 148, 124];
const TEXT: [u8; 3] = [233, 240, 240];

/// Use the same submitted limbs and frozen body poses as scene selection.
pub(super) fn visible_surface(
    scene: &Scene,
    live: Option<&Live>,
    eye: DVec3,
    dir: DVec3,
) -> Result<Option<VoxelHit<()>>> {
    let mut front = None;
    if let Some(live) = live {
        front = live
            .pick_editor_body(eye, dir, SELECT_M)
            .map(|(hit, _, _)| hit.distance);
        if let Some(hit) = live.animation.pick(eye, dir, front.unwrap_or(SELECT_M))? {
            front = Some(hit.distance_m);
        }
    }
    let hit = scene.surface_hit(eye.into(), dir.into(), front.unwrap_or(SELECT_M))?;
    Ok(hit.filter(|h| front.is_none_or(|d| h.distance_m < d)))
}

/// At an edge or corner use the most front-facing face, with XYZ tie order.
pub(super) fn entry_face(normal: [i8; 3], dir: DVec3) -> Option<usize> {
    let mut face = None;
    for (axis, n) in normal.into_iter().enumerate() {
        if n != 0 && face.is_none_or(|old: usize| dir[axis].abs() > dir[old].abs()) {
            face = Some(axis);
        }
    }
    face
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Stamp {
    lo: [i64; 3],
    hi: [i64; 3],
}

impl Stamp {
    fn at(hit: VoxelHit<()>, dir: DVec3, size: i64, carve: bool) -> Option<Self> {
        let face = entry_face(hit.entry_normal, dir)?;
        let mut lo = [0; 3];
        let mut hi = [0; 3];
        for a in 0..3 {
            let offset = if a != face {
                -(size / 2)
            } else {
                match (hit.entry_normal[a] > 0, carve) {
                    (true, false) => 1,
                    (false, false) => -size,
                    (true, true) => 1 - size,
                    (false, true) => 0,
                }
            };
            lo[a] = hit.voxel[a].checked_add(offset)?;
            hi[a] = lo[a].checked_add(size - 1)?;
        }
        Some(Self { lo, hi })
    }

    fn bounds(self, unit: f64) -> Bounds {
        Bounds {
            lo: self.lo.map(|x| x as f64 * unit),
            hi: self.hi.map(|x| (x as f64 + 1.) * unit),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Query {
    at: [f64; 2],
    eye: DVec3,
    angles: [f32; 3],
    view: Rect,
    panel: Rect,
    bodies: usize,
    voxels: u64,
}

pub(super) struct Brush {
    layers: Vec<String>,
    layer: usize,
    materials: Vec<String>,
    material: usize,
    size: usize,
    carve: bool,
    unit: f64,
    versions: (u64, u64),
    query: Option<Query>,
    stamp: Option<Stamp>,
}

impl Brush {
    fn open(scene: &Scene) -> Self {
        let layers: Vec<_> = scene.edit_layer_names().map(str::to_owned).collect();
        let palette = scene.materials();
        let materials = (1..palette.len())
            .map(|id| palette.name(id as u8))
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        Self {
            layer: layers.len().saturating_sub(1),
            layers,
            material: 0,
            materials,
            size: 0,
            carve: false,
            unit: scene.frame().voxel_m,
            versions: (scene.inspection_revision(), scene.materials_version()),
            query: None,
            stamp: None,
        }
    }

    // A general undo can change the scene's set of stores or materials.
    fn refresh(&mut self, scene: &Scene) -> bool {
        if self.versions == (scene.inspection_revision(), scene.materials_version()) {
            return false;
        }
        let mut current = Self::open(scene);
        if let Some(i) = current
            .layers
            .iter()
            .position(|s| Some(s) == self.layers.get(self.layer))
        {
            current.layer = i;
        }
        if let Some(i) = current
            .materials
            .iter()
            .position(|s| Some(s) == self.materials.get(self.material))
        {
            current.material = i;
        }
        current.carve = self.carve;
        current.size = self.size;
        *self = current;
        true
    }

    pub(super) fn invalidate(&mut self) {
        self.query = None;
        self.stamp = None;
    }
    pub(super) fn bounds(&self) -> Option<Bounds> {
        self.stamp.map(|s| s.bounds(self.unit))
    }
    pub(super) fn color(&self) -> [u8; 3] {
        if self.carve {
            CARVE
        } else {
            ADD
        }
    }

    fn target(
        &self,
        scene: &Scene,
        live: Option<&Live>,
        camera: &Camera,
        view: Rect,
        cursor: [f64; 2],
    ) -> Result<Option<Stamp>> {
        let Some(dir) = ray(camera, view, cursor) else {
            return Ok(None);
        };
        if self.layers.is_empty() || (!self.carve && self.materials.is_empty()) {
            return Ok(None);
        }
        Ok(visible_surface(scene, live, camera.pos, dir)?
            .and_then(|hit| Stamp::at(hit, dir, SIZES[self.size], self.carve)))
    }

    fn choose(&mut self, x: f64, y: f64) {
        let cycle = |i: usize, n: usize| {
            if n == 0 {
                0
            } else if x < 143. {
                (i + n - 1) % n
            } else {
                (i + 1) % n
            }
        };
        if (34. ..63.).contains(&y) {
            self.carve = x >= 160.;
        } else if (67. ..95.).contains(&y) {
            self.layer = cycle(self.layer, self.layers.len());
        } else if (97. ..125.).contains(&y) && !self.carve {
            self.material = cycle(self.material, self.materials.len());
        } else if (130. ..162.).contains(&y) {
            self.size = cycle(self.size, SIZES.len());
        }
        self.invalidate();
    }

    pub(super) fn panel(&self, scale: f64, notice: Option<&str>) -> Panel {
        let size = [WIDTH, 221].map(|s| (f64::from(s) * scale).ceil() as u32);
        let mut p = Panel {
            rgba: [25, 31, 37, 255].repeat((size[0] * size[1]) as usize),
            size,
            scale,
        };
        p.text(15., 9., 18., "Voxel brush", ACCENT);
        p.text(282., 11., 15., "Esc  Close", ADD);
        p.text(15., 39., 18., "Add", if self.carve { TEXT } else { ADD });
        p.text(
            165.,
            39.,
            18.,
            "Carve",
            if self.carve { CARVE } else { TEXT },
        );
        let layer = self
            .layers
            .get(self.layer)
            .map_or("No edit layer", String::as_str);
        let material = if self.carve {
            "air"
        } else {
            self.materials
                .get(self.material)
                .map_or("No solid material", String::as_str)
        };
        let size = format!(
            "{} × {} × {} voxels",
            SIZES[self.size], SIZES[self.size], SIZES[self.size]
        );
        for (label, value, y, enabled) in [
            ("Layer", layer, 70., true),
            ("Material", material, 100., !self.carve),
            ("Size", size.as_str(), 133., true),
        ] {
            p.text(15., y, 15., label, TEXT);
            if enabled {
                p.text(114., y, 16., "‹", ADD);
                p.text(344., y, 16., "›", ADD);
            }
            p.column(149., 334., y, 15., value, TEXT);
        }
        p.text(
            15.,
            170.,
            14.,
            "Click a surface to stamp. Ctrl+Z undoes one click.",
            TEXT,
        );
        p.column(
            15.,
            363.,
            194.,
            14.,
            notice.unwrap_or("Ctrl+Y redo     Ctrl+S save"),
            ACCENT,
        );
        p
    }
}

/// Keep a subpixel distant voxel visible. The world-space stamp stays exact.
pub(super) fn minimum_mark(rect: Rect, view: Rect, scale: f64) -> Rect {
    let minimum = (10. * scale).ceil() as u32;
    let axis = |v: i32, n: u32, low: i32, span: u32| {
        let size = n.max(minimum).min(span);
        (
            (v - (size - n) as i32 / 2).clamp(low, low + (span - size) as i32),
            size,
        )
    };
    let (x, w) = axis(rect.x, rect.w, view.x, view.w);
    let (y, h) = axis(rect.y, rect.h, view.y, view.h);
    Rect { x, y, w, h }
}

impl Editor {
    pub(super) fn toggle_brush(&mut self, scene: &Scene) {
        if self.close_brush() {
            return;
        }
        self.cancel_drag();
        self.cancel_assets();
        self.close_browser();
        self.brush = Some(Brush::open(scene));
        self.status(None);
    }

    pub fn close_brush(&mut self) -> bool {
        if self.brush.take().is_none() {
            return false;
        }
        self.status(None);
        true
    }

    pub fn update_brush_preview(
        &mut self,
        scene: &Scene,
        live: Option<&Live>,
        camera: &Camera,
        shown: vk::Rect2D,
    ) -> Result<()> {
        let Some(brush) = &mut self.brush else {
            return Ok(());
        };
        let (Some(cursor), Some(picture)) = (self.cursor, &self.picture) else {
            brush.invalidate();
            return Ok(());
        };
        let view = area(shown);
        let panel = picture.rect(view);
        if !view.holds(cursor) || panel.holds(cursor) {
            brush.invalidate();
            return Ok(());
        }
        let query = Query {
            at: cursor,
            eye: camera.pos,
            angles: [camera.yaw, camera.pitch, camera.fov_y],
            view,
            panel,
            bodies: live.map_or(0, Live::editor_snapshot_id),
            voxels: scene.voxels()?.revision(),
        };
        if brush.query != Some(query) {
            brush.stamp = brush.target(scene, live, camera, view, cursor)?;
            brush.query = Some(query);
        }
        Ok(())
    }

    pub fn brush_click(
        &mut self,
        scene: &mut Scene,
        live: Option<&Live>,
        camera: &Camera,
        shown: vk::Rect2D,
    ) -> Result<Option<bool>> {
        let (Some(cursor), Some(picture)) = (self.cursor, &self.picture) else {
            return Ok(self.brush.as_ref().map(|_| false));
        };
        let view = area(shown);
        let panel = picture.rect(view);
        let x = (cursor[0] - f64::from(panel.x)) / picture.scale;
        let y = (cursor[1] - f64::from(panel.y)) / picture.scale;
        let Some(brush) = &mut self.brush else {
            if self.active
                && self.graphics.is_none()
                && self.browser.is_none()
                && self.palette.is_none()
                && self.drag.is_none()
                && panel.holds(cursor)
                && (40. ..86.).contains(&x)
                && y < 29.
            {
                self.toggle_brush(scene);
                return Ok(Some(false));
            }
            return Ok(None);
        };
        if panel.holds(cursor) {
            if x >= 268. && y < 29. {
                self.close_brush();
            } else {
                brush.choose(x, y);
                self.status(None);
            }
            return Ok(Some(false));
        }
        // Recast at press time so successive clicks, undo or a camera move
        // between draws cannot stamp the previous preview.
        let Some(stamp) = brush.target(scene, live, camera, view, cursor)? else {
            return Ok(Some(false));
        };
        let material = if brush.carve {
            "air".to_owned()
        } else {
            brush.materials[brush.material].clone()
        };
        let layer = brush.layers[brush.layer].clone();
        brush.invalidate();
        self.apply_edit(
            scene,
            Change::Voxels {
                layer,
                brush: Shape::Box {
                    lo: stamp.lo,
                    hi: stamp.hi,
                },
                material,
            },
        )?;
        Ok(Some(true))
    }

    pub(super) fn refresh_brush(&mut self, scene: &Scene) {
        if self
            .brush
            .as_mut()
            .is_some_and(|brush| brush.refresh(scene))
        {
            self.picture = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::Path};
    use voxel_scene::{Overrides, Project, Registry};
    use winit::keyboard::{KeyCode, ModifiersState};

    #[test]
    fn stamps_cover_one_side_of_each_signed_face_and_ties_are_stable() {
        for axis in 0..3 {
            for sign in [-1i8, 1] {
                let mut normal = [0; 3];
                normal[axis] = sign;
                let cell = [-32_000_007, 5, 32_000_009];
                let hit = VoxelHit {
                    voxel: cell,
                    distance_m: 1.,
                    exit_m: 2.,
                    entry_normal: normal,
                    value: (),
                };
                for side in SIZES {
                    let dir = -DVec3::from_array(normal.map(f64::from));
                    let add = Stamp::at(hit, dir, side, false).unwrap();
                    let carve = Stamp::at(hit, dir, side, true).unwrap();
                    for a in 0..3 {
                        assert_eq!(add.hi[a] - add.lo[a] + 1, side);
                        assert_eq!(carve.hi[a] - carve.lo[a] + 1, side);
                        if a != axis {
                            assert_eq!(add.lo[a], cell[a] - side / 2);
                        }
                    }
                    if sign > 0 {
                        assert_eq!(add.lo[axis], cell[axis] + 1);
                        assert_eq!(carve.hi[axis], cell[axis]);
                    } else {
                        assert_eq!(add.hi[axis], cell[axis] - 1);
                        assert_eq!(carve.lo[axis], cell[axis]);
                    }
                }
            }
        }
        assert_eq!(entry_face([1, 1, -1], DVec3::new(-1., -1., 1.)), Some(0));
        assert_eq!(entry_face([1, 1, -1], DVec3::new(-1., -2., 1.)), Some(1));
        assert_eq!(entry_face([0; 3], DVec3::X), None);
    }

    #[test]
    fn letterboxed_signed_brush_uses_selected_store_and_normal_editor_history() -> Result<()> {
        let root = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
        let tmp = std::env::temp_dir().join(format!("lv-brush-editor-{}", std::process::id()));
        fs::create_dir_all(&tmp)?;
        let path = tmp.join("paint.scene.ron");
        let entry = format!(
            r#"(format:1,name:"brush",role:Scene,layers:[File({:?})],defs:{{"material":{{"ochre":(id:9,look:Hard(albedo:(0.9,0.2,0.1)))}},"layer":{{"terrain-edits":(is:Edits(store:"terrain",ground:false,standing:false)),"paint":(is:Edits(store:"paint",ground:false,standing:false))}}}})"#,
            root.scene("walk-course")
        );
        fs::write(&path, &entry)?;
        let open = || Scene::read(&path, &Registry::core(), &Overrides::default());
        let mut scene = open()?;
        let mut e = Editor::default();
        e.toggle(true);
        let shown = vk::Rect2D {
            offset: vk::Offset2D { x: 0, y: 100 },
            extent: vk::Extent2D {
                width: 1600,
                height: 900,
            },
        };
        let cam = Camera {
            pos: DVec3::new(2_000_000.03125, 3.5, -2_000_000.03125),
            yaw: 0.,
            pitch: -std::f32::consts::FRAC_PI_2,
            fov_y: 60f32.to_radians(),
        };
        let panel = |e: &mut Editor, scene: &mut Scene, x: f64, y: f64| -> Result<Option<bool>> {
            e.update_scale(1.5);
            let rect = e.picture.as_ref().unwrap().rect(area(shown));
            e.move_pointer([f64::from(rect.x) + 1.5 * x, f64::from(rect.y) + 1.5 * y]);
            e.brush_click(scene, None, &cam, shown)
        };
        assert_eq!(panel(&mut e, &mut scene, 56., 16.)?, Some(false));
        assert_eq!(e.brush.as_ref().unwrap().layer, 1);
        panel(&mut e, &mut scene, 120., 81.)?; // weaker named store
        panel(&mut e, &mut scene, 330., 109.)?; // sparse palette: id 9
        panel(&mut e, &mut scene, 330., 140.)?; // 3³
        e.update_scale(1.5);
        e.move_pointer([800., 550.]);
        e.update_brush_preview(&scene, None, &cam, shown)?;
        let stamp = e.brush.as_ref().unwrap().stamp.unwrap();
        assert_eq!(stamp.lo, [31_999_999, 0, -32_000_002]);
        assert_eq!(stamp.hi, [32_000_001, 2, -32_000_000]);
        assert_eq!(e.brush_click(&mut scene, None, &cam, shown)?, Some(true));
        let source = scene.edit_layer("terrain-edits")?;
        assert_eq!(source.read(|l| l.get(stamp.hi)), Some(9));
        assert!(scene.edit_layer("paint")?.read(|l| l.is_empty()));
        e.key(&mut scene, KeyCode::KeyZ, ModifiersState::CONTROL)?;
        assert_eq!(source.read(|l| l.get(stamp.hi)), None);
        e.key(&mut scene, KeyCode::KeyY, ModifiersState::CONTROL)?;
        e.key(&mut scene, KeyCode::KeyS, ModifiersState::CONTROL)?;
        assert_eq!(fs::read_to_string(&path)?, entry);
        drop(scene);
        let mut scene = open()?;
        assert_eq!(scene.voxels()?.voxel(stamp.hi), 9);
        // Carve the foremost voxel in the stronger store, undo reveals the paint.
        let mut e = Editor::default();
        e.toggle(true);
        e.toggle_brush(&scene);
        panel(&mut e, &mut scene, 204., 47.)?;
        e.update_scale(1.5);
        e.move_pointer([800., 550.]);
        e.update_brush_preview(&scene, None, &cam, shown)?;
        let carved = e.brush.as_ref().unwrap().stamp.unwrap();
        assert_eq!(carved.lo, carved.hi);
        assert_eq!(carved.lo[1], 2);
        assert_eq!(e.brush_click(&mut scene, None, &cam, shown)?, Some(true));
        assert_eq!(scene.voxels()?.voxel(carved.lo), 0);
        e.key(&mut scene, KeyCode::KeyZ, ModifiersState::CONTROL)?;
        assert_eq!(scene.voxels()?.voxel(carved.lo), 9);
        e.move_pointer([800., 60.]);
        e.update_brush_preview(&scene, None, &cam, shown)?;
        assert!(e.brush.as_ref().unwrap().bounds().is_none());
        assert_eq!(e.brush_click(&mut scene, None, &cam, shown)?, Some(false));
        // A drop over a tool goes to Assets. Text entry retains ownership
        // of B and a subsequent drop, including the hierarchy's ID field.
        let dropped = tmp.join("arch.vox");
        assert!(e.import_dropped(&scene, &dropped)?);
        assert!(e.brush.is_none() && e.palette.is_some());
        assert!(e
            .import_key(&scene, KeyCode::KeyB, Some("b"), ModifiersState::empty())
            .unwrap()
            .is_ok());
        assert!(e.cancel_assets());
        e.key(&mut scene, KeyCode::KeyH, ModifiersState::empty())?;
        assert!(e.id_input(&scene, None, KeyCode::KeyF, None, ModifiersState::CONTROL)?);
        assert!(e.id_input(
            &scene,
            None,
            KeyCode::KeyB,
            Some("b"),
            ModifiersState::empty()
        )?);
        assert!(!e.import_dropped(&scene, &dropped)?);
        assert!(e.browser.is_some() && e.brush.is_none() && e.palette.is_none());
        fs::remove_dir_all(tmp)?;
        Ok(())
    }
}
