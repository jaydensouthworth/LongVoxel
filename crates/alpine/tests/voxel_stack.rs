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
    for (variant, expected) in [
        (Variant::default(), 0xca10328d12abdab7),
        (
            Variant {
                no_forest: true,
                ..Default::default()
            },
            0x190dffe37d8b33ae,
        ),
        (
            Variant {
                scene_forest: true,
                ..Default::default()
            },
            0xfa4b36999381974e,
        ),
        (
            Variant {
                no_placed: true,
                ..Default::default()
            },
            0xa52c51ca01388b55,
        ),
    ] {
        let scene = alpine::open(&file, &reg, Overrides::default(), variant)?;
        let terrain = alpine::source(&scene)?.expect("Alpine terrain");
        let voxels = scene.voxels()?;
        assert_eq!(signature(voxels.as_ref(), &terrain), expected);
    }
    Ok(())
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
