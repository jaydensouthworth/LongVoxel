//! Exact leaf materials on a full solid and on its homogeneous children.
mod common;
use anyhow::Result;
use std::{fs, path::Path};
use voxel_engine::edit::Shape;
use voxel_scene::{OpenOptions, Overrides, Project, Registry, Scene};

#[test]
fn near_tree_retains_paint_on_the_sides_of_full_blocks() -> Result<()> {
    let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let scene = Scene::read(&project.scene("yard"), &Registry::core(), &Overrides::default())?;
    let (stone, oak) = (scene.materials().id("stone").unwrap(), scene.materials().id("oak").unwrap());
    let edited = scene.voxels()?;
    // In the first cube each 4³ leaf mixes the two materials. In the second
    // an entire layer of 4³ children is oak, and its parent mixes them.
    let cases = [([8128, 640, 8064], 1), ([8160, 640, 8064], 4)];
    edited.edit(|l| {
        for (lo, thickness) in cases {
            let hi = lo.map(|k| k + 15);
            l.fill(Shape::Box { lo, hi }, stone);
            l.fill(Shape::Box { lo, hi: [lo[0] + thickness - 1, hi[1], hi[2]] }, oak);
        }
    });
    let cache = std::env::temp_dir().join(format!("lv-painted-wall-{}", std::process::id()));
    let built = scene.build_voxels(&OpenOptions { cache_dir: cache.clone(), gen_angle: 0.001, quick: None })?;
    for (origin, thickness) in cases {
        for x in 0..16 {
            for y in 0..16 {
                for z in 0..16 {
                    let cell = [origin[0] + x, origin[1] + y, origin[2] + z];
                    let want = if x < thickness { oak } else { stone };
                    assert_eq!(edited.voxel(cell), want);
                    assert_eq!(common::material(&built, 0, cell.map(|k| (k as f64 + 0.5) / 16.)), Some(want), "{cell:?}");
                }
            }
        }
    }
    if cache.is_dir() { fs::remove_dir_all(cache)?; }
    Ok(())
}
