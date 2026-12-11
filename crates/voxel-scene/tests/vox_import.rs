//! Exercise the checked-in MagicaVoxel source through a real yard placement and both packed roots.
mod common;
use anyhow::Result;
use std::{fs, path::Path};
use voxel_engine::place::VoxelModel;
use voxel_scene::{import, IdText, OpenOptions, Overrides, Registry, Scene, Stack};

fn expected(x: i32, y: i32, z: i32, stone: u8, oak: u8) -> u8 {
    if !(0..16).contains(&x) || !(0..24).contains(&y) || !(0..12).contains(&z) {
        return 0;
    }
    if y >= 20 && (x < 4 || z >= 8) {
        oak
    } else if y < 20 && z >= 8 && !(4..12).contains(&x) {
        stone
    } else {
        0
    }
}

#[test]
fn original_vox_matches_lvm_near_voxels_and_far_silhouette() -> Result<()> {
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/scenes/yard-import");
    let dir = std::env::temp_dir().join(format!("longvoxel-vox-import-{}", std::process::id()));
    fs::create_dir_all(&dir)?;
    let over = Overrides::default();
    let registry = Registry::core();
    let stack = Stack::open(&assets.join("yard-import.scene.ron"), &registry, &over)?;
    let recipe = dir.join("arch.import.ron");
    fs::copy(assets.join("models/arch.import.ron"), &recipe)?;
    fs::copy(assets.join("models/arch.vox"), dir.join("arch.vox"))?;
    let output = import::vox(&recipe, &stack, &registry)?;
    let bytes = fs::read(&output)?;
    assert_eq!(bytes, fs::read(assets.join("models/arch.lvm"))?);
    fs::write(dir.join("arch.vox"), b"VOX ")?;
    let bad = import::vox(&recipe, &stack, &registry).unwrap_err();
    assert!(format!("{bad:#}").contains("truncated VOX integer"));
    assert_eq!(fs::read(&output)?, bytes);

    let scene = Scene::of(stack, &registry, &over)?;
    let mats = scene.materials();
    let (stone, oak) = (mats.id("stone").unwrap(), mats.id("oak").unwrap());
    let model = VoxelModel::read_lvm(&bytes[..], mats, 16 * 24 * 12)?;
    assert_eq!(model.grid().size, [16, 24, 12]);
    assert_eq!(model.grid().pivot, [0.; 3]);
    let source = scene.voxels()?;
    let origin = [511 * 16, 32 * 16, 506 * 16];
    let opts = OpenOptions {
        cache_dir: dir.join("cache"),
        gen_angle: 0.005,
        quick: None,
    };
    let built = scene.build_voxels(&opts)?;
    assert!(built.far_root.is_some());
    for z in 0..12 {
        for y in 0..24 {
            for x in 0..16 {
                let want = expected(x, y, z, stone, oak);
                assert_eq!(model.voxels()[(x + 16 * (y + 24 * z)) as usize], want);
                let cell = [
                    origin[0] + i64::from(x),
                    origin[1] + i64::from(y),
                    origin[2] + i64::from(z),
                ];
                assert_eq!(source.voxel(cell), want, "source at {cell:?}");
                let metres = cell.map(|v| (v as f64 + 0.5) / 16.);
                assert_eq!(
                    common::material(&built, 0, metres).unwrap_or(0),
                    want,
                    "near root at {cell:?}"
                );
            }
        }
    }
    // The shape is aligned to quarter-metre cells. Test empty space around it,
    // the opening between its legs, the roof, and the asymmetric cap on the left.
    for z in -1..4 {
        for y in 0..7 {
            for x in -1..5 {
                let [vx, vy, vz] = [x, y, z].map(|v| 4 * v + 2);
                let metres = [
                    f64::from(vx) / 16. + 511.,
                    f64::from(vy) / 16. + 32.,
                    f64::from(vz) / 16. + 506.,
                ];
                assert_eq!(
                    common::material(&built, 1, metres).unwrap_or(0),
                    expected(vx, vy, vz, stone, oak),
                    "far root at {metres:?}"
                );
            }
        }
    }
    let hit = scene
        .pick_placed_at([origin[0] + 1, origin[1] + 8, origin[2] + 9])?
        .unwrap();
    assert_eq!(hit.layer, "props");
    assert_eq!(hit.id, IdText("imported.arch".into()).id()?);
    fs::remove_dir_all(dir)?;
    Ok(())
}
