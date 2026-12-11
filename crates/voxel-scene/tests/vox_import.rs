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

/// Run with --ignored --nocapture. Times exclude fixture generation and initial scene parsing.
#[test]
#[ignore]
fn file_model_browse_and_first_placement_profile() -> Result<()> {
    use std::time::Instant;
    use voxel_engine::material::{Material, MaterialRegistry};
    use voxel_scene::kinds::{Rot, Transform};
    let dir = std::env::temp_dir().join(format!("lv-lvm-load-profile-{}", std::process::id()));
    fs::create_dir_all(&dir)?;
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../voxel-app/tests/data/camera-preview.layer.ron");
    let mut palette = MaterialRegistry::new();
    // File palette bytes intentionally differ from the material IDs in the scene.
    for (id, name) in [(21, "floor"), (42, "red")] {
        palette.set(id, name, Material::hard([0.5; 3], 0., 0.));
    }
    for (label, size) in [("gallery", [256, 128, 256]), ("striped", [96, 96, 96])] {
        let sample = |x: u32, y: u32, z: u32| -> u8 {
            if label == "striped" { return if (x+y+z)%2 == 0 { 21 } else { 42 }; }
            if y%32 <= 1 || (x%32 <= 1 && z%32 <= 1) { 21 }
            else if (x == 0 || z == 0) && y%32 >= 18 { 42 } else { 0 }
        };
        let path = dir.join("asset.lvm");
        let model = VoxelModel::from_fn(size, 16, sample).with_pivot([2.5, 0., 4.5])?;
        model.write_lvm(&palette, fs::File::create(&path)?)?;
        drop(model);
        let file = dir.join("asset.scene.ron");
        fs::write(&file, format!(r#"(format:1,name:"Asset",role:Scene,layers:[File({base:?})],
            defs:{{"model":{{"asset":(from:File("asset.lvm"))}}}},
            entities:[(id:"item",parts:{{"Transform":(at:(128,128,128)),"Placed":(model:"asset",layer:"props")}})])"#))?;
        let mut browse = Vec::new();
        let mut load = Vec::new();
        for n in 0..13 {
            let scene = Scene::read(&file, &Registry::core(), &Overrides::default())?;
            let start = Instant::now();
            let grids = scene.placement_models("asset")?;
            let picked = start.elapsed();
            let start = Instant::now();
            let source = scene.voxels()?;
            let placed = start.elapsed();
            assert_eq!(grids[0].1.size, size);
            assert_eq!(grids[0].1.pivot, [2.5, 0., 4.5]);
            // Include the asymmetrical rim and both sides of the internal floor/column boundaries.
            for x in [0, 1, 2, 31, 32, 33, size[0]-1] {
                for y in 0..size[1] {
                    for z in [0, 1, 2, 31, 32, 33, size[2]-1] {
                        let expected = match sample(x,y,z) { 21 => 1, 42 => 2, _ => 0 };
                        assert_eq!(source.voxel([2046+i64::from(x),2048+i64::from(y),2044+i64::from(z)]), expected);
                    }
                }
            }
            if n != 0 { browse.push(picked); load.push(placed); }
        }
        browse.sort();
        load.sort();
        eprintln!("{label}: {} voxel bytes, {} LVM bytes, browse median {:?} worst {:?}, first placement median {:?} worst {:?} (12 repeats)",
            size.into_iter().product::<u32>(), fs::metadata(path)?.len(), browse[6], browse[11], load[6], load[11]);
        let mut scene = Scene::read(&file, &Registry::core(), &Overrides::default())?;
        let _source = scene.voxels()?;
        let id = scene.id("item").unwrap();
        let original = scene.typed::<Transform>(id).unwrap().clone();
        let mut scaled = original.clone();
        scaled.scale = 1.125;
        let mut rotated = original.clone();
        rotated.rot = Rot::Yaw(0.25_f32.to_degrees());
        for (label, field, pose) in [("scale", "scale", scaled), ("free turn", "rot", rotated)] {
            let mut preview_times = Vec::new();
            let mut release_times = Vec::new();
            for i in 0..13 {
                let gesture = scene.begin_transform_preview(id)?;
                let start = Instant::now();
                scene.set(id, &pose)?;
                let display = start.elapsed();
                scene.take_placement_boxes();
                let start = Instant::now();
                let undo = gesture.commit_field(&mut scene, field)?;
                let release = start.elapsed();
                assert!(scene.take_placement_boxes().is_empty(), "releasing a displayed pose rebuilt geometry");
                assert_eq!(*scene.typed::<Transform>(id).unwrap(), pose);
                scene.apply(undo)?;
                assert_eq!(*scene.typed::<Transform>(id).unwrap(), original);
                if i > 0 {
                    preview_times.push(display);
                    release_times.push(release);
                }
            }
            preview_times.sort();
            release_times.sort();
            eprintln!("{size:?} {label}: scene preview median {:?} worst {:?}, field release median {:?} worst {:?}",
                preview_times[6], preview_times[11], release_times[6], release_times[11]);
        }
    }
    fs::remove_dir_all(dir)?;
    Ok(())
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
