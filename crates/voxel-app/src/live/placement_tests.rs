//! Exercise the viewer's cached start and its live change notifications.
//! The buffer mirror applies the same byte regions as Vulkan's uploader.
use super::*;
use std::time::{Duration, Instant};
use voxel_engine::stream::StreamInit;
use voxel_engine::world::{GpuNode, META_LEAF};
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
        if n.has_direct_material() {
            out.extend(n.base.to_le_bytes());
        } else if n.meta & META_LEAF != 0 {
            out.extend_from_slice(n.leaf_payload(mats));
        } else {
            pending.extend((n.base..n.base + bits.count_ones()).rev());
        }
    }
    out
}

struct Mirror {
    nodes: Vec<GpuNode>,
    mats: Vec<u8>,
    normals: Vec<u16>,
    roots: Vec<u32>,
}

impl Mirror {
    fn begin(
        base: voxel_scene::Built,
        scene: &Scene,
        opt: &OpenOptions,
        boxes: Vec<voxel_engine::place::VoxelBox>,
        eye: [f64; 3],
        node_cap: u32,
        mat_cap: u32,
    ) -> (Live, Self) {
        let roots = base.trees.iter().map(|t| t.root).collect();
        let mut nodes = base.world.nodes.clone();
        let mut mats = bytemuck::cast_slice(&base.world.materials_packed).to_vec();
        let mut normals: Vec<u16> = bytemuck::cast_slice(&base.world.normals_packed).to_vec();
        let stream = Streamer::new(StreamInit {
            nodes: base.world.nodes,
            normals: normals.clone(),
            mats_used: base.world.material_count as u32,
            node_cap, mat_cap,
            trees: base.trees,
            registry: scene.materials().clone(),
            gen_angle: opt.gen_angle,
            built_for: eye,
            hysteresis: Some(1.0),
        });
        nodes.resize(node_cap as usize, bytemuck::Zeroable::zeroed());
        mats.resize(mat_cap as usize, 0u8);
        normals.resize(node_cap as usize, 0);
        queue_placements(&stream, boxes, eye);
        let live = Live::new(stream, Options { streaming: true, seen: false, quiet_settle: false });
        (live, Self { nodes, mats, normals, roots })
    }

    fn settle(&mut self, stream: &Streamer, eye: [f64; 3], pass: &str) -> anyhow::Result<()> {
        let start = Instant::now();
        loop {
            stream.set_camera(eye);
            for packet in stream.drain(usize::MAX) {
                for (regions, buf) in packet.regions.iter().zip([
                    bytemuck::cast_slice_mut(&mut self.nodes),
                    self.mats.as_mut_slice(),
                    bytemuck::cast_slice_mut(&mut self.normals),
                ]) {
                    for &(src, dst, len) in regions {
                        buf[dst as usize..dst as usize + len as usize]
                            .copy_from_slice(&packet.blob[src as usize..(src + len) as usize]);
                    }
                }
            }
            if start.elapsed() > Duration::from_millis(120) && stream.settled() {
                return Ok(());
            }
            anyhow::ensure!(start.elapsed() < Duration::from_secs(180), "{pass}: streamer timed out");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn compare(&self, full: &voxel_scene::Built, pass: &str) {
        for (i, &root) in self.roots.iter().enumerate() {
            let a = canonical(&self.nodes, &self.mats, &self.normals, root);
            let b = canonical(
                &full.world.nodes,
                bytemuck::cast_slice(&full.world.materials_packed),
                bytemuck::cast_slice(&full.world.normals_packed),
                full.trees[i].root,
            );
            let first = a.iter().zip(&b).position(|(a,b)| a != b);
            assert!(a == b, "{pass} tree {i}: {} vs {} reachable bytes, first difference {:?}",
                a.len(), b.len(), first.map(|at| (at, a[at], b[at])));
        }
    }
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
    let eye = [8.; 3];
    let (mut live, mut mirror) = Mirror::begin(base, &scene, &opt, boxes, eye, 8192, 8192 * 32);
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
        mirror.settle(live.streamer(), eye, pass)?;
        mirror.compare(&scene.build_voxels(&opt)?, pass);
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

/// The ordinary authored yard with its walls and cairn, plus stable rows
/// of the same file's post model. No editor or renderer is needed.
#[test]
#[ignore = "CPU timing and full-tree comparison for the ordinary yard"]
fn compare_streamed_yard_placements() -> anyhow::Result<()> {
    use std::fmt::Write as _;
    let file = voxel_scene::Project::find(std::path::Path::new(env!("CARGO_MANIFEST_DIR")))?.scene("yard");
    let original = std::fs::read_to_string(&file)?;
    let reg = Registry::core();
    let over = Overrides::default();
    let cache = std::env::temp_dir().join(format!("longvoxel-yard-overlay-{}", std::process::id()));
    std::fs::create_dir(&cache)?;
    let opt = OpenOptions { cache_dir: cache.clone(), gen_angle: 0.002, quick: None };
    let rows: Vec<usize> = std::env::var("LV_OVERLAY_ROWS").map_or_else(
        |_| Ok(vec![0,1000]), |v| v.split(',').map(str::parse).collect()
    )?;
    for rows in rows {
        let mut placed = String::new();
        for i in 0..rows {
            let x = 16.0 + (i * 1301 % 3967) as f64 / 4.;
            let z = 16.0 + (i * 307 % 3943) as f64 / 4.;
            writeln!(placed, r#"(id: "scattered.{i}", parts: {{ "Placed": (layer:"props", model:"yard:post"), "Transform": (at: ({x},32.,{z})) }}),"#)?;
        }
        let text = original.replacen("entities: [", &format!("entities: [{placed}"), 1);
        let layer = Layer::parse(&file, &text)?;
        let scene = Scene::of(Stack::open_layer(layer, &reg, &over)?, &reg, &over)?;
        let eye = scene.anchor();
        let start = Instant::now();
        let (base, boxes) = scene.build_streamed_voxels(&opt)?;
        let opened = start.elapsed();
        assert!(boxes.len() >= 4 + rows);
        let full = scene.build_voxels(&opt)?;
        let node_cap = (full.world.nodes.len() * 2 + 200000) as u32;
        let mat_cap = (full.world.material_count * 2 + 1_000_000) as u32;
        let start = Instant::now();
        let (live, mut mirror) = Mirror::begin(base, &scene, &opt, boxes, eye, node_cap, mat_cap);
        mirror.settle(live.streamer(), eye, "yard")?;
        let settled = start.elapsed();
        eprintln!("yard with {rows} extra placements: cache opened in {opened:.3?}, overlay settled in {settled:.3?}, {} full nodes, {} material bytes", full.world.nodes.len(), full.world.material_count);
        mirror.compare(&full, &format!("yard +{rows}"));
    }
    std::fs::remove_dir_all(cache)?;
    Ok(())
}

#[test]
fn a_painted_face_survives_streaming_and_remerges_when_repainted() -> anyhow::Result<()> {
    use voxel_engine::edit::Shape;
    let project = voxel_scene::Project::find(std::path::Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let scene = Scene::read(&project.scene("yard"), &Registry::core(), &Overrides::default())?;
    let cache = std::env::temp_dir().join(format!("lv-stream-painted-face-{}", std::process::id()));
    let opt = OpenOptions { cache_dir: cache.clone(), gen_angle: 0.001, quick: None };
    let lo = [8128, 640, 8064];
    let hi = lo.map(|v| v + 15);
    let stone = scene.materials().id("stone").unwrap();
    let oak = scene.materials().id("oak").unwrap();
    let edited = scene.voxels()?;
    edited.edit(|l| l.fill(Shape::Box { lo, hi }, stone));
    let base = scene.build_voxels(&opt)?;
    let corner = base.trees[0].corner;
    let root_size = base.world.root_size_vox as i64;
    let nodes = (base.world.nodes.len() + 200_000) as u32;
    let materials = (base.world.material_count + 1_000_000) as u32;
    let eye = scene.anchor();
    let (live, mut mirror) = Mirror::begin(base, &scene, &opt, vec![], eye, nodes, materials);
    for (width, material) in [(1, oak), (4, oak), (4, stone)] {
        let end = [lo[0] + width - 1, hi[1], hi[2]];
        edited.edit(|l| l.fill(Shape::Box { lo, hi: end }, material));
        live.streamer().rebuild_world(lo, end);
        mirror.settle(live.streamer(), eye, "repaint")?;
        mirror.compare(&scene.build_voxels(&opt)?, "repaint");
    }
    // Carve one wall of the first 4³ leaf, paint one of its remaining voxels
    // and repaint it. Check the exact record the uploader received each time.
    let carved = [lo[0], lo[1] + 3, lo[2] + 3];
    let point = [lo[0] + 1, lo[1], lo[2]];
    for (from, to, paint, direct) in [(lo, carved, 0, true), (point, point, oak, false), (point, point, stone, true)] {
        edited.edit(|layer| layer.fill(Shape::Box { lo: from, hi: to }, paint));
        live.streamer().rebuild_world(from, to);
        mirror.settle(live.streamer(), eye, "sparse repaint")?;
        mirror.compare(&scene.build_voxels(&opt)?, "sparse repaint");
        let mut local = [0, 1, 2].map(|axis| point[axis] - corner[axis]);
        let mut edge = root_size;
        let mut index = mirror.roots[0];
        loop {
            let n = mirror.nodes[index as usize];
            let mask = u64::from(n.mask[0]) | u64::from(n.mask[1]) << 32;
            edge /= 4;
            let [x, y, z] = local.map(|v| v / edge);
            let bit = 1u64 << (x + 4 * y + 16 * z);
            assert_ne!(mask & bit, 0);
            let rank = (mask & (bit - 1)).count_ones();
            if n.meta & META_LEAF != 0 {
                assert_eq!(edge, 1);
                assert_eq!(mask.count_ones(), 48);
                assert_eq!(n.has_direct_material(), direct);
                assert_eq!(n.meta & voxel_engine::world::META_MATERIAL_PAIR != 0, !direct && voxel_engine::world::material_pairs_enabled());
                let received = n.leaf_material(&mirror.mats, rank);
                assert_eq!(received, if direct { stone } else { oak });
                break;
            }
            assert!(!n.has_direct_material());
            index = n.base + rank;
            local = local.map(|v| v % edge);
        }
    }
    drop(live);
    if cache.is_dir() { std::fs::remove_dir_all(cache)?; }
    Ok(())
}
