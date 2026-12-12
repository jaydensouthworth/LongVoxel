//! Orthographic thumbnails from the same material bytes used for placement.
//! Sample voxel faces from the camera toward the origin. The three slab
//! intersections and all DDA steps are in model space.
use super::draw::{Color, Ui};
use glam::{IVec2, Vec3};
use voxel_engine::material::MaterialRegistry;
use voxel_scene::Scene;
mod cache;
pub(super) use cache::Cache;

pub(super) const WIDTH: usize = 104;
pub(super) const HEIGHT: usize = 80;

pub struct Thumbnail {
    pub(super) image: Vec<[u8; 4]>,
}

pub(super) fn albedo(c: [f32; 3], light: f32) -> Color {
    c.map(|v| (v.max(0.).mul_add(light, 0.).sqrt() * 255.).round() as u8)
}

impl Thumbnail {
    #[cfg(test)]
    pub fn new(scene: &Scene, name: &str) -> Option<Self> {
        let models = scene.placement_models(name).ok()?;
        let (member, grid) = models.first()?;
        Self::member(scene, member, *grid)
    }

    #[cfg(test)]
    pub fn member(
        scene: &Scene,
        name: &str,
        grid: voxel_engine::source::PrefabGrid,
    ) -> Option<Self> {
        let [sx, sy, sz] = grid.size.map(|n| n as usize);
        // Browsing a set or a large imported volume should never require
        // baking the entire set into an editor allocation.
        if sx.checked_mul(sy)?.checked_mul(sz)? > 8 << 20 {
            return None;
        }
        Self::render(scene.materials(), scene.bake_model(name).ok()?)
    }

    pub fn rig(scene: &Scene, name: &str) -> Option<Self> {
        let actor = scene.new_actor(name).ok()?;
        Self::render(
            scene.materials(),
            scene.bake_rig_pose(&actor, 0., 8 << 20).ok()?,
        )
    }
    pub fn template(scene: &Scene, name: &str) -> Option<Self> {
        Self::render(scene.materials(), scene.bake_template(name, 8 << 20).ok()??)
    }

    pub(super) fn render(
        palette: &MaterialRegistry,
        baked: voxel_engine::place::VoxelModel,
    ) -> Option<Self> {
        let grid = baked.grid();
        let [sx, sy, _] = grid.size.map(|n| n as usize);
        let materials = baked.voxels();
        let size = Vec3::from_array(grid.size.map(|n| n as f32));
        let forward = Vec3::new(-0.76, -0.60, -1.).normalize();
        let step = -forward.recip();
        let right = forward.cross(Vec3::Y).normalize();
        let up = right.cross(forward);
        let w = right.abs().dot(size);
        let h = up.abs().dot(size);
        let scale = (w / (WIDTH as f32 - 5.)).max(h / (HEIGHT as f32 - 5.));
        let mut image = vec![[0; 4]; WIDTH * HEIGHT];
        let table: [[_; 3]; 256] = std::array::from_fn(|i| {
            let m = palette.albedo(i as u8);
            [0.65, 1.15, 0.87].map(|l| albedo(m, l))
        });
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let p = size * 0.5
                    + (right * (x as f32 + 0.5 - WIDTH as f32 * 0.5)
                        + up * (HEIGHT as f32 * 0.5 - y as f32 - 0.5))
                        * scale;
                let near = (p - size) * step;
                let far = p * step;
                let mut face = near.max_position();
                let start = near[face];
                if start >= far.min_element() {
                    continue;
                }
                let mut cell = (p + forward * start).floor().min(size - 1.).as_ivec3();
                let mut t = (p - cell.as_vec3()) * step;
                while cell.min_element() >= 0 {
                    let [i, j, k] = cell.to_array().map(|v| v as usize);
                    let id = materials[i + sx * (j + sy * k)];
                    if id != 0 {
                        let [r, g, b] = table[id as usize][face];
                        image[y * WIDTH + x] = [r, g, b, 255];
                        break;
                    }
                    face = t.min_position();
                    t[face] += step[face];
                    cell[face] -= 1;
                }
            }
        }
        Some(Self { image })
    }

    pub fn draw(&self, ui: &mut Ui, cx: f32, cy: f32, h: f32) {
        let s = ui.s * h / HEIGHT as f32;
        let x0 = (ui.s * cx - s * WIDTH as f32 * 0.5).round() as i32;
        let y0 = (ui.s * cy - s * HEIGHT as f32 * 0.5).round() as i32;
        for j in 0..(s * HEIGHT as f32).floor() as i32 {
            let y = (j as f32 / s) as usize;
            for i in 0..(s * WIDTH as f32).floor() as i32 {
                let x = (i as f32 / s) as usize;
                let [r, g, b, a] = self.image[y * WIDTH + x];
                ui.canvas.blend(IVec2::new(x0 + i, y0 + j), [r, g, b], a);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use voxel_scene::{Overrides, Registry};
    #[test]
    fn each_gate_model_has_visible_voxels_and_background() -> anyhow::Result<()> {
        let file = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/scenes/waystation/waystation.scene.ron");
        let scene = Scene::read(&file, &Registry::core(), &Overrides::default())?;
        let mut count = 0;
        for (name, _) in scene.defs("model") {
            let t = Thumbnail::new(&scene, name).unwrap();
            let n = t.image.iter().filter(|px| px[3] != 0).count();
            assert!((100..WIDTH * HEIGHT).contains(&n), "{name} {n}");
            count += 1;
        }
        assert_eq!(count, 9);
        let gate = Thumbnail::template(&scene, "gate").unwrap();
        let blue = Thumbnail::template(&scene, "blue-gate").unwrap();
        assert_ne!(gate.image, blue.image);
        assert!(gate.image.iter().filter(|px| px[3] != 0).count() > 250);
        assert!(scene.bake_template("gate", 100).is_err());
        Ok(())
    }
}
