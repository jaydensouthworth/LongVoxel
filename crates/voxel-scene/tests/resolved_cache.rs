//! The same procedural tree through a cold build, deferred quick start and warm open.
use anyhow::Result;
use std::path::Path;
use std::time::Instant;
use voxel_engine::cache;
use voxel_scene::{Layer, OpenOptions, Overrides, Registry, Scene, Stack};

fn scene(anchor: [f64; 3]) -> Result<Scene> {
    with_materials(anchor, 1, 2)
}

fn with_materials(anchor: [f64; 3], stone: u8, twin: u8) -> Result<Scene> {
    let text = r#"(
        format: 1, name: "cache/fixture", role: Scene,
        defs: {
            "world": { "main": (voxel_m: 0.0625, depth: 5, block: 16, place_seed: 1,
                                far: Some((depth: 4, voxel_m: 1.0))) },
            "material": {
                "stone": (id: STONE, look: Hard(albedo: (0.3, 0.29, 0.27))),
                "twin":  (id: TWIN,  look: Hard(albedo: (0.3, 0.29, 0.27))),
            },
            "layer": { "ground": (is: Generator(kind: "core:flat", with: (top_m: 2.5, surface: "stone"))) },
        },
        entities: [ (id: "start", parts: {"Spawn": (), "View": ()}) ],
    )"#;
    let reg = Registry::core();
    let over = Overrides {
        anchor: Some(anchor),
        ..Default::default()
    };
    let text = text
        .replace("STONE", &stone.to_string())
        .replace("TWIN", &twin.to_string());
    let layer = Layer::parse(Path::new("cache.scene.ron"), &text)?;
    Scene::of(Stack::open_layer(layer, &reg, &over)?, &reg, &over)
}

#[test]
fn deferred_worlds_use_the_resolved_file_and_immutable_voxels() -> Result<()> {
    let at = [32., 8., 32.];
    let scratch = std::env::temp_dir().join(format!("longvoxel-resolved-{}", std::process::id()));
    let full = OpenOptions {
        cache_dir: scratch.join("reference"),
        gen_angle: 0.04,
        quick: None,
    };
    let quick = OpenOptions {
        cache_dir: scratch.join("quick"),
        gen_angle: full.gen_angle,
        quick: Some(4.0),
    };
    let clock = Instant::now();
    let expected = scene(at)?.build_voxels(&full)?;
    let cold = clock.elapsed();
    let opened = scene(at)?;
    let built = opened.build_voxels(&quick)?;
    assert_eq!(built.deferred.len(), 2);
    for work in &built.deferred {
        let coarse = opened.cache_file(&quick, work.kind, quick.gen_angle * 4.0);
        assert!(coarse.0.is_file());
        assert_eq!(
            opened.cache_file(&quick, work.kind, full.gen_angle),
            (work.slot.file.clone(), work.slot.key)
        );
        assert!(!work.slot.file.exists());
    }
    // An edit after launch must appear in the stream, and never in the cache.
    let p = [512, 128, 512];
    opened.voxels()?.edit(|layer| layer.set(p, 1));
    let filled = |source: &dyn voxel_engine::source::VoxelSource| {
        source.sample_block(p, 1, &mut [0; 64], &mut [0.; 3]) & 1
    };
    assert_eq!(filled(built.trees[0].source.as_ref()), 1);
    assert_eq!(filled(built.deferred[0].source.as_ref()), 0);
    cache::build_in_background(built.deferred, opened.materials().clone())?
        .join()
        .unwrap();

    let runtime = scene(at)?;
    let clock = Instant::now();
    let warm = runtime.build_voxels(&quick)?;
    let warm_time = clock.elapsed();
    assert!(warm.deferred.is_empty());
    assert_eq!(warm.world.material_count, expected.world.material_count);
    assert_eq!(
        bytemuck::cast_slice::<_, u8>(&warm.world.nodes),
        bytemuck::cast_slice::<_, u8>(&expected.world.nodes)
    );
    assert_eq!(warm.world.materials_packed, expected.world.materials_packed);
    assert_eq!(warm.world.normals_packed, expected.world.normals_packed);
    assert_eq!(warm.far_root, expected.far_root);
    for what in ["near", "far"] {
        let (file, key) = runtime.cache_file(&quick, what, full.gen_angle);
        assert!(!cache::load(&file, key)?.nodes.is_empty());
        assert!(cache::load(&file, key ^ 1).is_err());
    }
    eprintln!(
        "full cold {cold:?}; full warm {warm_time:?}; {} joint nodes",
        warm.world.nodes.len()
    );
    std::fs::remove_dir_all(scratch)?;
    Ok(())
}

#[test]
fn distant_voxel_anchors_remain_distinct_inside_the_same_window() -> Result<()> {
    let x = 32_000_000.0;
    let a = scene([x, 2.5, 32.])?;
    let b = scene([x + 0.0625, 2.5, 32.])?;
    assert_eq!(a.anchor()[0] as f32, b.anchor()[0] as f32);
    assert_eq!((b.anchor()[0] - a.anchor()[0]) / a.frame().voxel_m, 1.0);
    assert_eq!(a.corners(), b.corners());
    assert_ne!(a.corners()[0], [0; 3]);
    assert_ne!(a.cache_key("near", 0.01), b.cache_key("near", 0.01));
    Ok(())
}

#[test]
fn equal_looking_materials_swapping_ids_change_a_named_generators_key() -> Result<()> {
    let anchor = [32., 8., 32.];
    let before = with_materials(anchor, 1, 2)?;
    let after = with_materials(anchor, 2, 1)?;
    assert_eq!(
        before.materials().gpu_bytes(),
        after.materials().gpu_bytes()
    );
    let material_at_ground =
        |scene: &Scene| -> Result<u8> { Ok(scene.voxels()?.voxel([128, 39, 128])) };
    assert_eq!(
        (material_at_ground(&before)?, material_at_ground(&after)?),
        (1, 2)
    );
    assert_ne!(
        before.cache_key("near", 0.01),
        after.cache_key("near", 0.01)
    );
    Ok(())
}
