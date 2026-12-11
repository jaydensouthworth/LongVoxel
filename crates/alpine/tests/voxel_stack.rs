//! Samples from the procedural Alpine tree before its placement rules became scene rows.
use alpine::{AlpineSource, Variant};
use std::path::Path;
use voxel_engine::source::VoxelSource;
use voxel_scene::{Overrides, Project, Registry};

fn signature(src: &dyn VoxelSource, ground: &AlpineSource) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    let mut add = |v: u64| hash = (hash ^ v).wrapping_mul(0x100000001b3);
    add(src.prefabs().len() as u64);
    // Sample the skin, the forest above it and coarse cells over the hillside.
    for i in 0..48i64 {
        let (x, z) = (30128 * 16 + (137 * i % 859), 30788 * 16 - (193 * i % 1607));
        let y = (ground.height_m(x as f64 / 16.0, z as f64 / 16.0, 0.1).0 * 16.0) as i64;
        for cell in [1, 4, 16, 64, 256] {
            let size = 4 * cell;
            let origin = [x, y + (i % 3 - 1) * cell, z].map(|p| p.div_euclid(size) * size);
            let mut mats = [0; 64];
            let mut normal = [0.; 3];
            add(src.sample_block(origin, cell, &mut mats, &mut normal));
            for row in mats.chunks_exact(8) {
                add(u64::from_le_bytes(row.try_into().unwrap()));
            }
            for axis in normal {
                add(axis.to_bits() as u64);
            }
            add(src.child_mask(origin, size));
        }
    }
    // Probe individual tree blocks as well as the cells representing them.
    for z in 0..12 {
        for x in 0..12 {
            let Some((_, at)) = ground.tree_placement(5021 + x, 5131 + z) else {
                continue;
            };
            for dy in 0..8 {
                let origin = [at[0] + 16, at[1] + 16 * dy, at[2] + 16];
                let instance = src.instance_at(origin);
                add(instance.map_or(0, |r| 1 + r.prefab as u64));
                let mut mats = [0; 64];
                add(src.sample_block(origin, 4, &mut mats, &mut [0.; 3]));
            }
        }
    }
    hash
}

#[test]
fn authored_layers_reproduce_the_original_hillside_at_all_detail_levels() -> anyhow::Result<()> {
    let mut reg = Registry::core();
    alpine::register(&mut reg);
    let file = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?.scene("alpine");
    // Original code-built stack (9df24e0), sampled on a fresh thread per variant.
    // Reusing its thread across variants could carry ground-only columns into the forest.
    for (name, variant, expected) in [
        ("default", Variant::default(), 0xca10328d12abdab7),
        (
            "no_forest",
            Variant {
                no_forest: true,
                ..Default::default()
            },
            0x190dffe37d8b33ae,
        ),
        (
            "scene_forest",
            Variant {
                scene_forest: true,
                ..Default::default()
            },
            0x061fefcba4434093,
        ),
        (
            "no_placed",
            Variant {
                no_placed: true,
                ..Default::default()
            },
            0x2b6187f1b5c2db14,
        ),
    ] {
        let scene = alpine::open(&file, &reg, Overrides::default(), variant)?;
        let terrain = alpine::source(&scene)?.expect("Alpine terrain");
        let voxels = scene.voxels()?;
        assert_eq!(signature(voxels.as_ref(), &terrain), expected, "{name}");
    }
    Ok(())
}

#[test]
fn ground_and_intrinsic_forest_keep_their_own_coarse_columns() {
    use alpine::terrain::mat::{LEAF_DARK, LITTER};

    let ground = AlpineSource::new(1337).ground_only();
    let forest = AlpineSource::new(1337);
    // This 16 m cell block has four samples above the ground in the original forest.
    let sample = |source: &AlpineSource| {
        let mut materials = [0; 64];
        let mask = source.sample_block([481280, 20480, 491520], 256, &mut materials, &mut [0.; 3]);
        (mask, [12, 28, 44, 60].map(|i| materials[i]))
    };
    let bare = (0xefff_efff_efff_efff, [0; 4]);
    let wooded = (u64::MAX, [LEAF_DARK, LITTER, LEAF_DARK, LEAF_DARK]);
    assert_eq!(sample(&ground), bare);
    assert_eq!(sample(&forest), wooded);
    assert_eq!(sample(&ground), bare);
}

#[test]
fn each_authored_boulder_parameter_decides_the_world_key() -> anyhow::Result<()> {
    use voxel_scene::{file::raw, Change, Target};
    let mut reg = Registry::core();
    alpine::register(&mut reg);
    let file = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?.scene("alpine");
    let mut scene = alpine::open(&file, &reg, Overrides::default(), Variant::default())?;
    let key = |s: &voxel_scene::Scene| s.cache_key("near", 0.01);
    let original = key(&scene);
    let mut keys = std::collections::HashSet::new();
    for field in [
        "seed: 45086",
        "plot: 7",
        "sunk: 7",
        "whole_blocks: true",
        "base: 0.05",
        "high: 0.24",
        "from_m: 1251.0",
        "over_m: 702.0",
        "dry_m: 0.7",
        "",
    ] {
        let value = format!("Placed(models: [\"alpine:boulder\"], by: Rule(kind: \"alpine:boulders\", with: ({field})))");
        let change = Change::Set {
            target: Target::Def("layer".into(), "boulders".into()),
            kind: "layer".into(),
            field: "is".into(),
            value: Some(raw(&value)?),
        };
        let undo = scene.apply(change)?;
        if field.is_empty() {
            assert_eq!(key(&scene), original, "omitted defaults");
        } else {
            assert_ne!(key(&scene), original, "{field}");
            assert!(
                keys.insert(key(&scene)),
                "{field} shares another choice's key"
            );
        }
        scene.apply(undo)?;
        assert_eq!(key(&scene), original);
    }
    let change = Change::Set {
        target: Target::Def("model".into(), "alpine:boulder".into()),
        kind: "model".into(),
        field: "from".into(),
        value: Some(raw("Made(by: \"alpine:boulders\", with: (count: 6))")?),
    };
    scene.apply(change)?;
    assert_ne!(key(&scene), original);
    assert!(keys.insert(key(&scene)));
    Ok(())
}

#[test]
fn cold_and_warm_worlds_match_for_every_forest_variant() -> anyhow::Result<()> {
    use std::time::Instant;
    use voxel_scene::OpenOptions;

    let mut reg = Registry::core();
    alpine::register(&mut reg);
    let file = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?.scene("alpine");
    let opt = OpenOptions {
        cache_dir: std::env::temp_dir()
            .join(format!("alpine-variant-cache-{}", std::process::id())),
        gen_angle: 0.05,
        quick: None,
    };
    let (x, z) = (30128., 30788.);
    let y = AlpineSource::new(1337).height_m(x, z, 0.1).0 + 6.;
    let over = Overrides {
        anchor: Some([x, y, z]),
        no_far: true,
        ..Default::default()
    };
    let mut keys = std::collections::HashSet::new();
    for name in ["default", "no-forest", "scene-forest", "no-placed"] {
        let variant = || Variant {
            depth: Some(5),
            no_forest: name == "no-forest",
            scene_forest: name == "scene-forest",
            no_placed: name == "no-placed",
            ..Default::default()
        };
        let scene = alpine::open(&file, &reg, over.clone(), variant())?;
        let (path, key) = scene.cache_file(&opt, "near", opt.gen_angle);
        assert!(keys.insert(key));
        let start = Instant::now();
        let cold = scene.build_voxels(&opt)?.world;
        let cold_ms = start.elapsed().as_secs_f64() * 1000.;
        assert!(path.is_file());
        let other = alpine::open(&file, &reg, over.clone(), variant())?;
        let start = Instant::now();
        let warm = other.build_voxels(&opt)?.world;
        let warm_ms = start.elapsed().as_secs_f64() * 1000.;
        assert_eq!(cold.material_count, warm.material_count);
        assert_eq!(cold.nodes.len(), warm.nodes.len());
        for (a, b) in cold.nodes.iter().zip(&warm.nodes) {
            assert_eq!((a.mask, a.base, a.meta), (b.mask, b.base, b.meta));
        }
        assert_eq!(cold.materials_packed, warm.materials_packed);
        assert_eq!(cold.normals_packed, warm.normals_packed);
        eprintln!(
            "{name}: key {key:016x}, {} nodes, cold {cold_ms:.2} ms, warm {warm_ms:.2} ms",
            cold.nodes.len()
        );
    }
    std::fs::remove_dir_all(opt.cache_dir)?;
    Ok(())
}
