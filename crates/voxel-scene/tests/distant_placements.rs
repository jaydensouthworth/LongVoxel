//! Authored RON entities, through their model files, both voxel windows
//! and the editor picker. The far cells are 25 cm, the near voxels 6.25 cm.
use std::path::Path;
use voxel_engine::material::{Material, MaterialRegistry};
use voxel_engine::place::VoxelModel;
mod common;
use common::material;
use voxel_scene::{IdText, OpenOptions, Overrides, Registry, Scene, Stack};

const SCENE: &str = r#"(
    format: 1, name: "outposts", role: Scene,
    defs: {
        "world": { "main": (voxel_m: 0.0625, depth: 5, block: 16, place_seed: 9,
                            far: Some((depth: 11, voxel_m: 0.25))) },
        "material": {
            "rock": (id: 2, look: Hard(albedo: (0.4, 0.4, 0.4))),
            "copper": (id: 17, look: Hard(albedo: (0.7, 0.2, 0.1))),
        },
        "layer": {
            "ground": (is: Generator(kind: "core:flat", with: (top_m: -1000000.0, surface: "rock"))),
            "props": (is: Placed(by: List)),
        },
        "model": {
            "wall": (from: Made(by: "core:box", with: (size: (32, 512, 256), material: "rock"))),
            "tower": (from: File("tower.lvm")),
        },
    },
    entities: [
        (id: "entry", parts: { "Spawn": (), "View": (fov_deg: 60.0), "Transform": (at: (0.0, 1028.0, -32.5)) }),
        (id: "tower.west", parts: {
            "Placed": (layer: "props", model: "wall"), "Transform": (at: (-204800.25, 1024.125, -32.5)) }),
        (id: "outpost", parts: { "Transform": (at: (204800.25, 1024.125, -32.5), rot: Yaw(37.0)) }),
        (id: "tower.east", parent: Some("outpost"), parts: {
            "Placed": (layer: "props", model: "tower"),
            "Transform": (at: (0.0, 0.25, 0.0), rot: Quat(0.0, 0.70710677, 0.0, 0.70710677)) }),
    ],
)"#;

fn open(file: &Path, anchor: [f64; 3]) -> anyhow::Result<Scene> {
    let reg = Registry::core();
    let over = Overrides {
        anchor: Some(anchor.map(f64::from)),
        ..Default::default()
    };
    Scene::of(Stack::open(file, &reg, &over)?, &reg, &over)
}

#[test]
fn ron_placed_models_on_both_horizons_reopen_and_pick_the_same_entity_up_close(
) -> anyhow::Result<()> {
    let dir = std::env::temp_dir().join(format!(
        "longvoxel-distant-placements-{}",
        std::process::id()
    ));
    std::fs::create_dir(&dir)?;
    let file = dir.join("outposts.scene.ron");
    std::fs::write(&file, SCENE)?;
    // This file's copper has byte 7. The scene's copper has byte 17.
    let mut palette = MaterialRegistry::new();
    palette.set(7, "copper", Material::hard([0.7, 0.2, 0.1], 0., 0.));
    let model = VoxelModel::from_fn([96, 208, 64], 16, |x, y, z| {
        if x < 36 || (y < 10 && z < 12) {
            7
        } else {
            0
        }
    })
    .with_pivot([21.5, 3., 47.])?;
    model.write_lvm(&palette, std::fs::File::create(dir.join("tower.lvm"))?)?;
    let opts = OpenOptions {
        cache_dir: dir.join("cache"),
        gen_angle: 0.000005,
        quick: None,
    };
    let targets = [
        ("tower.east", "tower", 204800.25, 1024.375, 17),
        ("tower.west", "wall", -204800.25, 1024.125, 2),
    ];
    for _opening in 0..2 {
        let scene = open(&file, [0., 1028., -32.5])?;
        let built = scene.build_voxels(&opts)?;
        assert!(built.far_root.is_some());
        for (_, _, x, y, mat) in targets {
            assert_eq!(material(&built, 0, [x, y + 1., -32.5]), None);
            let mut pixels = 0;
            for dx in -5..=5 {
                for dy in 1..=8 {
                    for dz in -5..=5 {
                        if let Some(seen) = material(
                            &built,
                            1,
                            [x + f64::from(dx), y + f64::from(dy), -32.5 + f64::from(dz)],
                        ) {
                            assert_eq!(seen, mat, "wrong authored model on the horizon at {x} m");
                            pixels += 1;
                        }
                    }
                }
            }
            assert!(pixels > 0, "far model at {x} m");
            assert_eq!(
                material(&built, 1, [x, y + 60., -32.5]),
                None,
                "sky above model"
            );
        }
    }
    for (label, model_name, x, base, mat) in targets {
        let scene = open(&file, [x, base + 1., -32.5])?;
        let built = scene.build_voxels(&opts)?;
        // In the file model this is inside its upright, 1 m above the
        // off-centre pivot, after both the parent's and child's rotation.
        let at = [x, base + 1., -32.5];
        let voxel = at.map(|m| (m * 16.).floor() as i64);
        assert_eq!(material(&built, 0, at), Some(mat));
        let hit = scene.pick_placed_at(voxel)?.expect("pick at the pivot");
        assert_eq!(hit.id, IdText(label.into()).id()?);
        assert_eq!(
            (hit.layer.as_str(), hit.model.as_str()),
            ("props", model_name)
        );
        assert!((0..3).all(|a| hit.corner[a] <= voxel[a]));
        assert!(scene
            .pick_placed_at([voxel[0], voxel[1] + 1024, voxel[2]])?
            .is_none());
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn repeating_landmarks_survive_cached_roots_and_ordered_live_overlays() -> anyhow::Result<()> {
    let dir = std::env::temp_dir().join(format!("longvoxel-rows-{}", std::process::id()));
    std::fs::create_dir(&dir)?;
    let file = dir.join("rows.scene.ron");
    let options = OpenOptions {
        cache_dir: dir.join("cache"),
        gen_angle: 0.0000005,
        quick: None,
    };
    let mut last_key = None;
    for (outer, material_id) in [("below", 2), ("above", 17)] {
        let mut fixture = SCENE[..SCENE.find(r#"        "layer":"#).unwrap()].to_string();
        fixture.push_str(
            r#"
          "layer": {
            "empty": (is: Generator(kind: "core:flat", with: (top_m: -1000000.0, surface: "rock"))),
            "below": (is: Placed(by: List)),
            "row": (is: Placed(models: ["post", "cap"], by: Rule(kind: "core:array",
                with: (origin: (-3276800, 16384, -640), count: (5, 2), spacing: (1638400, 64))))),
            "above": (is: Placed(by: List)),
          },
          "model": {
            "post": (from: Made(by: "core:box", with: (size: (16, 16, 16), material: "rock"))),
            "cap": (from: Made(by: "core:box", with: (size: (16, 16, 16), material: "copper"))),
          },
        },
        entities: [
          (id: "entry", parts: {"Spawn": (), "View": (), "Transform": (at: (0., 1025., -40.))}),
          (id: "overlay", parts: {"Placed": (layer: "target", model: "cap"),
            "Transform": (at: (0.5, 1024., -39.5))}),
        ],
        )"#,
        );
        std::fs::write(&file, fixture.replace("target", outer))?;
        let scene = open(&file, [0., 1025., -40.])?;
        let key = scene.cache_key("far", options.gen_angle);
        assert_eq!(
            *last_key.get_or_insert(key),
            key,
            "an entity polluted the cache key"
        );
        let (cache, boxes) = scene.build_streamed_voxels(&options)?;
        assert_eq!(boxes.len(), 1);
        assert_eq!(material(&cache, 1, [0.5, 1024.5, -39.5]), Some(2));
        let live = scene.build_voxels(&options)?;
        let staged = scene.build_voxels_at([0., 1025., -40.], options.gen_angle)?;
        for built in [&cache, &live, &staged] {
            for i in [-2, -1, 1, 2] {
                for z in [-39.5, -35.5] {
                    let p = [102400. * f64::from(i) + 0.5, 1024.5, z];
                    assert_eq!(material(built, 0, p), None);
                    assert_eq!(
                        material(built, 1, p),
                        Some(if i % 2 == 0 { 2 } else { 17 }),
                        "{p:?}"
                    );
                    assert_eq!(material(built, 1, [p[0] + 2., p[1], z]), None);
                }
            }
        }
        for built in [&live, &staged] {
            for tree in 0..2 {
                assert_eq!(
                    material(built, tree, [0.5, 1024.5, -39.5]),
                    Some(material_id),
                    "{outer}, root {tree}"
                );
            }
        }
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
