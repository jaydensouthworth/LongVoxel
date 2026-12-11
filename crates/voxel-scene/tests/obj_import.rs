mod common;

use anyhow::Result;
use std::{fs, path::Path};
use voxel_engine::place::VoxelModel;
use voxel_scene::{import, IdText, OpenOptions, Overrides, Project, Registry, Scene, Stack};

#[test]
fn mesh_recipe_rebuilds_the_placed_rotated_yard_buttress() -> Result<()> {
    let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let root = project.scene("yard-mesh");
    let assets = root.parent().unwrap().join("models");
    let dir = std::env::temp_dir().join(format!("lv-yard-mesh-{}", std::process::id()));
    fs::create_dir_all(&dir)?;
    for name in ["buttress.obj", "buttress.mtl", "buttress.import.ron"] {
        fs::copy(assets.join(name), dir.join(name))?;
    }
    let reg = Registry::core();
    let over = Overrides::default();
    let stack = Stack::open(&root, &reg, &over)?;
    let out = import::model(&dir.join("buttress.import.ron"), &stack, &reg)?;
    let bytes = fs::read(&out)?;
    assert_eq!(bytes, fs::read(assets.join("buttress.lvm"))?);
    let scene = Scene::of(stack, &reg, &over)?;
    let model = VoxelModel::read_lvm(&bytes[..], scene.materials(), 32 * 24 * 12)?;
    assert_eq!(model.grid().size, [32, 24, 12]);
    assert_eq!(model.grid().pivot, [16., 0., 8.]);
    let stone = scene.materials().id("stone").unwrap();
    let oak = scene.materials().id("oak").unwrap();
    let edited = scene.voxels()?;
    let built = scene.build_voxels(&OpenOptions {
        cache_dir: dir.join("cache"),
        gen_angle: 0.004,
        quick: None,
    })?;
    let owner = IdText("imported.buttress".into()).id()?;
    for ([x, y, z], mat) in [
        ([4, 15, 6], 0),
        ([4, 3, 6], stone),
        ([29, 6, 6], stone),
        ([18, 23, 6], oak),
        ([26, 17, 6], oak),
    ] {
        assert_eq!(model.voxels()[x + 32 * (y + 24 * z)], mat);
        let cell = [
            511 * 16 + 7 - z as i64,
            32 * 16 + y as i64,
            506 * 16 + x as i64 - 16,
        ];
        assert_eq!(edited.voxel(cell), mat);
        let metres = cell.map(|p| (p as f64 + 0.5) / 16.);
        assert_eq!(common::material(&built, 0, metres).unwrap_or(0), mat);
        assert_eq!(
            scene.pick_placed_at(cell)?.map(|hit| hit.id),
            (mat != 0).then_some(owner)
        );
    }
    // A quarter-metre cell entirely inside a single material, including the
    // opening, must carry that material in the rotated far tree.
    let mut seen = std::collections::BTreeSet::new();
    for z in (0..12).step_by(4) {
        for y in (0..24).step_by(4) {
            for x in (0..32).step_by(4) {
                let mut fine = std::collections::BTreeSet::new();
                for dz in 0usize..4 {
                    for dy in 0usize..4 {
                        for dx in 0usize..4 {
                            fine.insert(model.voxels()[x + dx + 32 * (y + dy + 24 * (z + dz))]);
                        }
                    }
                }
                let centre = [
                    511. + (6. - z as f64) / 16.,
                    32. + (y as f64 + 2.) / 16.,
                    506. + (x as f64 - 14.) / 16.,
                ];
                let actual = common::material(&built, 1, centre).unwrap_or(0);
                assert!(fine.contains(&actual), "{centre:?}: far material {actual}, fine materials {fine:?}");
                seen.insert(actual);
            }
        }
    }
    assert_eq!(seen, [0, stone, oak].into_iter().collect());
    // The old, valid output survives an invalid replacement material.
    let recipe = dir.join("buttress.import.ron");
    fs::write(
        &recipe,
        fs::read_to_string(&recipe)?.replace("\"oak\"", "\"missing\""),
    )?;
    assert!(format!(
        "{:#}",
        import::model(&recipe, &Stack::open(&root, &reg, &over)?, &reg).unwrap_err()
    )
    .contains("unknown scene material"));
    assert_eq!(fs::read(out)?, bytes);
    fs::remove_dir_all(dir)?;
    Ok(())
}
