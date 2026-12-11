//! Exercise the viewer's cached start and its live change notifications.
//! The buffer mirror applies the same byte regions as Vulkan's uploader.
use super::*;
use std::time::{Duration, Instant};
use voxel_engine::stream::StreamInit;
use voxel_engine::world::{leaf_bytes, GpuNode, META_HOMOG, META_LEAF};
use voxel_scene::{IdText, Layer, OpenOptions, Overrides, Registry, Scene, Stack};

fn canonical(nodes: &[GpuNode], mats: &[u8], normals: &[u16], root: u32) -> Vec<u8> {
    let mut out = vec![];
    let mut pending = vec![root];
    while let Some(i) = pending.pop() {
        let n = nodes[i as usize];
        let bits = u64::from(n.mask[0]) | u64::from(n.mask[1]) << 32;
        out.extend(bits.to_le_bytes());
        out.extend(n.meta.to_le_bytes());
        out.extend(normals[i as usize].to_le_bytes());
        if n.meta & META_HOMOG != 0 {
            out.extend(n.base.to_le_bytes());
        } else if n.meta & META_LEAF != 0 {
            out.extend_from_slice(
                &mats[n.base as usize..n.base as usize + leaf_bytes(bits, n.meta)],
            );
        } else {
            pending.extend((n.base..n.base + bits.count_ones()).rev());
        }
    }
    out
}

#[test]
fn cached_placement_overlay_and_live_moves_match_a_full_build_in_each_gpu_buffer(
) -> anyhow::Result<()> {
    let text = r#"(
        format: 1, name: "overlay", role: Scene,
        defs: {
            "world": { "main": (voxel_m: 0.0625, depth: 4, block: 16, place_seed: 1,
                              far: Some((depth: 5, voxel_m: 1.))) },
            "material": { "rock": (id: 2, look: Hard(albedo: (0.4, 0.4, 0.4))) },
            "layer": {
                "ground": (is: Generator(kind: "core:flat", with: (top_m: -10000., surface: "rock"))),
                "props": (is: Placed(by: List)),
            },
            "model": { "tower": (from: Made(by: "core:box", with: (size: (21, 35, 17), material: "rock"))) },
        },
        entities: [
            (id: "eye", parts: { "Spawn": (), "View": (), "Transform": (at: (8., 8., 8.)) }),
            (id: "near", parts: { "Placed": (layer:"props", model:"tower"), "Transform": (at: (8., 7., 8.)) }),
            (id: "far", parts: { "Placed": (layer:"props", model:"tower"), "Transform": (at: (-200., 7., 8.)) }),
        ],
    )"#;
    let reg = Registry::core();
    let over = Overrides::default();
    let layer = Layer::parse(std::path::Path::new("overlay.scene.ron"), text)?;
    let mut scene = Scene::of(Stack::open_layer(layer, &reg, &over)?, &reg, &over)?;
    let cache = std::env::temp_dir().join(format!("longvoxel-live-overlay-{}", std::process::id()));
    std::fs::create_dir(&cache)?;
    let opt = OpenOptions {
        cache_dir: cache.clone(),
        gen_angle: 0.0001,
        quick: None,
    };
    let (seed, _) = scene.build_streamed_voxels(&opt)?;
    assert!(seed.world.nodes.iter().all(|n| n.mask == [0; 2]));
    let files = ["near", "far"].map(|what| scene.cache_file(&opt, what, opt.gen_angle).0);
    let clean = files.each_ref().map(|p| std::fs::read(p).unwrap());
    drop(seed);

    // An authored hand placement and an authored voxel override can overlap
    // at startup. The private tree and the cached stream must agree on both.
    let edits = scene.voxels()?;
    let on_tower = [128, 114, 128];
    assert_eq!(edits.voxel(on_tower), 2);
    assert!(scene.pick_placed_at(on_tower)?.is_some());
    edits.edit(|layer| layer.set(on_tower, 0));
    assert_eq!(edits.voxel(on_tower), 0);
    assert!(scene.pick_placed_at(on_tower)?.is_none());
    let (base, boxes) = scene.build_streamed_voxels(&opt)?;
    assert!(base.world.nodes.iter().all(|n| n.mask == [0; 2]));
    assert_eq!(boxes.len(), 3);
    let roots: Vec<u32> = base.trees.iter().map(|t| t.root).collect();
    let cap = 8192;
    let mut nodes = base.world.nodes.clone();
    let mut mats = bytemuck::cast_slice(&base.world.materials_packed).to_vec();
    let mut normals: Vec<u16> = bytemuck::cast_slice(&base.world.normals_packed).to_vec();
    let eye = [8.; 3];
    let stream = Streamer::new(StreamInit {
        nodes: base.world.nodes,
        normals: normals.clone(),
        mats_used: base.world.material_count as u32,
        node_cap: cap,
        mat_cap: cap * 32,
        trees: base.trees,
        registry: scene.materials().clone(),
        gen_angle: opt.gen_angle,
        built_for: eye,
        hysteresis: Some(1.0),
    });
    nodes.resize(cap as usize, bytemuck::Zeroable::zeroed());
    mats.resize((cap * 32) as usize, 0u8);
    normals.resize(cap as usize, 0);
    queue_placements(&stream, boxes, eye);
    let mut live = Live::new(
        stream,
        Options {
            streaming: true,
            seen: false,
            quiet_settle: false,
        },
    );
    let mut picture = super::tests::Told::default();
    for pass in ["startup", "move", "terrain", "hide"] {
        if pass == "move" {
            let id = IdText("near".into()).id()?;
            let transform = voxel_scene::kinds::Transform {
                at: [12., 8., 9.],
                ..Default::default()
            };
            scene.set(id, &transform)?;
        } else if pass == "terrain" {
            // Cut through the moved prop and continue into empty space.
            let p = [192, 131, 144];
            assert_eq!(edits.voxel(p), 2);
            let shape = voxel_engine::edit::Shape::Box {
                lo: [178, 130, 125],
                hi: [208, 141, 163],
            };
            let (lo, hi) = edits.edit(|layer| layer.fill(shape, 0));
            assert_eq!(edits.voxel(p), 0);
            live.changed(lo, hi, Who::Hand, Some(&mut picture));
        } else if pass == "hide" {
            scene.apply(voxel_scene::Change::SetOff {
                target: voxel_scene::Target::Entity(IdText("far".into())),
                off: true,
            })?;
        }
        let boxes = scene.take_placement_boxes();
        if matches!(pass, "move" | "hide") {
            assert!(!boxes.is_empty());
            live.placements_changed(boxes, eye, &mut picture);
        }
        let start = Instant::now();
        loop {
            live.streamer().set_camera(eye);
            let packets = live.streamer().drain(usize::MAX);
            for packet in packets {
                for (regions, buf) in packet.regions.iter().zip([
                    bytemuck::cast_slice_mut(&mut nodes),
                    mats.as_mut_slice(),
                    bytemuck::cast_slice_mut(&mut normals),
                ]) {
                    for &(src, dst, len) in regions {
                        buf[dst as usize..dst as usize + len as usize]
                            .copy_from_slice(&packet.blob[src as usize..(src + len) as usize]);
                    }
                }
            }
            if start.elapsed() > Duration::from_millis(120) && live.streamer().settled() {
                break;
            }
            anyhow::ensure!(
                start.elapsed() < Duration::from_secs(10),
                "{pass}: streamer timed out"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        let full = scene.build_voxels(&opt)?;
        for (i, &root) in roots.iter().enumerate() {
            let a = canonical(&nodes, &mats, &normals, root);
            let b = canonical(
                &full.world.nodes,
                bytemuck::cast_slice(&full.world.materials_packed),
                bytemuck::cast_slice(&full.world.normals_packed),
                full.trees[i].root,
            );
            assert!(
                a == b,
                "{pass} tree {i}: {} vs {} reachable bytes, first difference {:?}",
                a.len(),
                b.len(),
                a.iter().zip(&b).position(|(a, b)| a != b)
            );
        }
        assert_eq!(files.each_ref().map(|p| std::fs::read(p).unwrap()), clean);
    }
    std::fs::remove_dir_all(cache)?;
    Ok(())
}

#[test]
fn overlay_boxes_merge_in_absolute_64_m_cells_and_start_nearest_the_camera() {
    use voxel_engine::place::VoxelBox;
    let make = |x: i64| VoxelBox {
        lo: [x, 0, 0],
        hi: [x + 3, 1, 1],
    };
    let got = placement_regions(
        vec![make(-1025), make(1), make(-1024), make(-1000)],
        [-64., 0., 0.],
    );
    assert_eq!(
        got,
        vec![
            make(-1025),
            VoxelBox {
                lo: [-1024, 0, 0],
                hi: [-997, 1, 1]
            },
            make(1)
        ]
    );
}

#[test]
#[ignore = "CPU timing for sparse startup overlay preparation"]
fn time_placement_overlay_preparation() {
    use voxel_engine::place::VoxelBox;
    for rows in [1000, 100000] {
        let boxes: Vec<_> = (0..rows)
            .map(|i| {
                let p = [i % 1000 * 48 - 24000, 3000 + i % 30, i / 1000 * 192 - 10000];
                VoxelBox {
                    lo: p,
                    hi: p.map(|v| v + 16),
                }
            })
            .collect();
        let t = Instant::now();
        let regions = placement_regions(boxes, [0., 200., 0.]);
        eprintln!(
            "{rows} placements: {} 64 m cells in {:.3} ms",
            regions.len(),
            t.elapsed().as_secs_f64() * 1000.
        );
    }
}
