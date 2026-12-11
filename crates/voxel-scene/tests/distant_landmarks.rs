use std::path::Path;
use voxel_engine::edit::Shape;
use voxel_engine::world::{META_HOMOG, META_LEAF};
use voxel_scene::{Built, Layer, OpenOptions, Overrides, Registry, Scene, Stack};

const DISTANCE_M: i64 = 204_800;
const HEIGHT_M: i64 = 1_024;
const Z_M: i64 = 32;
const STONE: u8 = 2;

// The near window is 64 metres across. The far window covers 1,048.576 km
// with 16 m voxels. Sky behind the towers makes a false hit easy to spot.
fn authored_scene(anchor: [f64; 3], towers: bool) -> Scene {
    let text = r#"(
        format: 1, name: "landmark", role: Scene,
        defs: {
            "world": { "main": (voxel_m: 0.0625, depth: 5, block: 16, place_seed: 1,
                                far: Some((depth: 8, voxel_m: 16.0))) },
            "material": { "stone": (id: 2, look: Hard(albedo: (0.3, 0.29, 0.27))) },
            "layer": { "ground": (is: Generator(kind: "core:flat", with: (top_m: -1000000.0, surface: "stone"))) },
        },
        entities: [
            (id: "start", parts: { "Spawn": (), "View": (fov_deg: 60.0),
                                  "Transform": (at: (0.0, 1024.0, 32.0)) }),
        ],
    )"#;
    let reg = Registry::core();
    let over = Overrides { anchor: Some(anchor), ..Default::default() };
    let layer = Layer::parse(Path::new("landmark.scene.ron"), text).unwrap();
    let scene = Scene::of(Stack::open_layer(layer, &reg, &over).unwrap(), &reg, &over).unwrap();
    if !towers { return scene; }
    add_towers(&scene, DISTANCE_M);
    scene
}

fn add_towers(scene: &Scene, distance_m: i64) {
    scene.voxels().unwrap().edit(|edit| {
        for sign in [-1, 1] {
            let centre = [sign * distance_m, HEIGHT_M, Z_M].map(|m| m * 16);
            let half_extent = [256 * 16, 512 * 16, 256 * 16];
            let lo = [0, 1, 2].map(|i| centre[i] - half_extent[i]);
            let hi = [0, 1, 2].map(|i| centre[i] + half_extent[i] - 1);
            edit.fill(Shape::Box { lo, hi }, STONE);
            // On arrival, sample this single air cell inside the tower and its stone neighbour.
            edit.set(centre, 0);
        }
    });
}

// Decode the packed buffers uploaded to the GPU, including the material
// byte of a coarse brick. An out-of-window sample has no material.
fn material_at(built: &Built, tree: usize, world_m: [f64; 3]) -> Option<u8> {
    let tree = &built.trees[tree];
    let mut size = 4i64.pow(tree.depth);
    let mut q = [0, 1, 2].map(|a| (world_m[a] * tree.units_per_m + tree.offset[a]).floor() as i64);
    if q.iter().any(|&v| v < 0 || v >= size) {
        return None;
    }
    let mut index = tree.root as usize;
    loop {
        let node = built.world.nodes[index];
        let mask = u64::from(node.mask[0]) | (u64::from(node.mask[1]) << 32);
        size /= 4;
        let [x, y, z] = q.map(|v| v / size);
        let bit = 1u64 << (x + 4*y + 16*z);
        if mask & bit == 0 {
            return None;
        }
        if node.meta & META_HOMOG != 0 {
            return Some(node.base as u8);
        }
        let address = (node.base + (mask & (bit - 1)).count_ones()) as usize;
        if node.meta & META_LEAF != 0 {
            let bytes = bytemuck::cast_slice(&built.world.materials_packed);
            return Some(node.leaf_material(bytes, (mask & (bit - 1)).count_ones()));
        }
        q = q.map(|v| v % size);
        index = address;
    }
}

#[test]
fn authored_towers_at_204_km_reach_the_far_tree_and_resolve_on_arrival() {
    let cache = std::env::temp_dir().join(format!("longvoxel-landmark-{}", std::process::id()));
    let opts = OpenOptions { cache_dir: cache.clone(), gen_angle: 0.001, quick: None };
    let anchor = [0.0, HEIGHT_M as f64, Z_M as f64];
    std::fs::create_dir(&cache).unwrap();
    let bare = authored_scene(anchor, false);
    let files = ["near", "far"].map(|kind| bare.cache_file(&opts, kind, opts.gen_angle).0);
    let mut saved = None;
    for pass in ["cold", "procedural cache present"] {
        if pass != "cold" {
            let base = bare.build_voxels(&opts).unwrap();
            assert!(base.world.nodes.iter().all(|n| n.mask == [0; 2]), "unmodified sky");
            saved = Some(files.each_ref().map(|path| std::fs::read(path).unwrap()));
        }
        // Runtime edits belong to this opening of the scene.
        let scene = authored_scene(anchor, true);
        let built = scene.build_voxels(&opts).unwrap();
        for sign in [-1, 1] {
            let x = (sign * DISTANCE_M) as f64;
            let target = [x + 8.0, HEIGHT_M as f64 + 8.0, Z_M as f64 + 8.0];
            assert_eq!(material_at(&built, 0, target), None, "distant near window");
            assert_eq!(material_at(&built, 1, target), Some(STONE), "{pass} far material at {x}");
            let first_hit = |y: f64| (0..=DISTANCE_M).step_by(16).find(|distance| {
                material_at(&built, 1, [(distance * sign) as f64, y, Z_M as f64 + 8.0]).is_some()
            });
            let face = first_hit(target[1]).expect("ray reaches the tower");
            assert!((face - (DISTANCE_M - 256)).abs() <= 256, "far LOD of tower face, at {face} m");
            assert_eq!(first_hit(HEIGHT_M as f64 + 1024.0), None, "clear sky above the tower");
            eprintln!("{pass}, looking towards {x} metres: first occupied far cell {face} m away, sky above");
        }
        if let Some(bytes) = &saved {
            assert_eq!(files.each_ref().map(|path| std::fs::read(path).unwrap()), *bytes);
        } else {
            assert!(files.iter().all(|path| !path.exists()), "private edited build leaves the procedural cache cold");
        }
    }
    for sign in [-1, 1] {
        let x = (sign * DISTANCE_M) as f64;
        let scene = authored_scene([x, HEIGHT_M as f64, Z_M as f64], true);
        let built = scene.build_voxels(&opts).unwrap();
        let centre = [x, HEIGHT_M as f64, Z_M as f64];
        assert_eq!(material_at(&built, 0, centre), None, "6.25 cm opening on arrival");
        let beside = [x + 0.0625, centre[1], centre[2]];
        assert_eq!(material_at(&built, 0, beside), Some(STONE), "wall beside the opening");
        eprintln!("near tree at {x} metres: 6.25 cm opening and adjacent stone verified");
    }
    std::fs::remove_dir_all(cache).unwrap();

}

/// A real close and reopen. Only the RON and region packs carry the
/// towers, their material names and the single-voxel apertures across.
#[test]
fn scene_save_restores_distant_silhouettes_and_fine_detail_from_disk() {
    use voxel_scene::SimMode;
    let dir = std::env::temp_dir().join(format!("lv-saved-landmarks-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let root = dir.join("test.scene.ron");
    let anchor = [0.0, HEIGHT_M as f64, Z_M as f64];
    let base = authored_scene(anchor, false);
    let reg = Registry::core();
    std::fs::write(&root, base.stack().layers()[0].text(Some(&reg))).unwrap();
    let read = |x: f64| Scene::read(&root, &reg, &Overrides {
        anchor: Some([x, anchor[1], anchor[2]]), ..Default::default()
    }).unwrap();
    let opts = OpenOptions { cache_dir: dir.join("cache"), gen_angle: 0.001, quick: None };
    let mut scene = read(0.0);
    add_towers(&scene, DISTANCE_M);
    let remote_sites = [-2_000_000, 2_000_000].map(|x| [x * 16 + 1, HEIGHT_M * 16, Z_M * 16]);
    for cell in remote_sites {
        scene.apply(voxel_scene::Change::Voxels {
            layer: "edits".into(), brush: Shape::Box { lo: cell, hi: cell }, material: "stone".into(),
        }).unwrap();
    }
    let files = scene.save().unwrap();
    assert_eq!(files.iter().filter(|p| p.extension().is_some_and(|e| e == "lvr")).count(), 4);
    let index = dir.join("test.edits/shapes.ron");
    let saved = std::fs::read(&index).unwrap();
    assert!(scene.save().unwrap().is_empty());
    scene.session(SimMode::Stepped).unwrap();
    scene.voxels().unwrap().edit(|l| l.fill(Shape::Box { lo: [-4096; 3], hi: [4096; 3] }, STONE));
    assert!(scene.save().unwrap().is_empty(), "a play session has no authored writes");
    assert_eq!(std::fs::read(&index).unwrap(), saved);
    drop(scene);
    let mut scene = read(0.0);
    let built = scene.build_voxels(&opts).unwrap();
    assert!(scene.save().unwrap().is_empty(), "same logical data produces the same bytes");
    let check_sites = |built: &Built, stone| {
        for sign in [-1, 1] {
            let x = (sign * DISTANCE_M) as f64;
            assert_eq!(material_at(built, 1, [x + 8.0, HEIGHT_M as f64 + 8.0, Z_M as f64]), Some(stone));
            let local = read(x).build_voxels(&opts).unwrap();
            assert_eq!(material_at(&local, 0, [x, HEIGHT_M as f64, Z_M as f64]), None, "opening at {x} m");
            assert_eq!(material_at(&local, 0, [x+0.0625, HEIGHT_M as f64, Z_M as f64]), Some(stone), "wall at {x} m");
        }
        for cell in remote_sites {
            let centre = cell.map(|i| (i as f64 + 0.5) / 16.0);
            let local = read(centre[0]).build_voxels(&opts).unwrap();
            assert_eq!(material_at(&local, 0, centre), Some(stone), "saved remote edit at {centre:?}");
            for dx in [-0.0625, 0.0625] {
                assert_eq!(material_at(&local, 0, [centre[0] + dx, centre[1], centre[2]]), None);
            }
        }
    };
    check_sites(&built, STONE);
    // The packs bind through material names if registration slots change.
    reassign_stone(&root);
    let recoloured = read(0.0).build_voxels(&opts).unwrap();
    check_sites(&recoloured, 7);
    std::fs::remove_dir_all(dir).unwrap();
}

fn reassign_stone(root: &Path) {
    let text = std::fs::read_to_string(root).unwrap();
    assert_eq!(text.matches("id: 2").count(), 1);
    std::fs::write(root, text.replace("id: 2", "id: 7")).unwrap();
}

/// Edits delivered after opening the scene must appear in the actual
/// buffers sent to a stationary viewport, including after Play and Stop.
// Compare reachable nodes, normals and materials independently of the slots
// assigned by the streaming allocator when it returns to the first site.
fn subtree_bytes(image: &Built, node: usize, out: &mut Vec<u8>) {
    let n = image.world.nodes[node];
    out.extend(bytemuck::bytes_of(&n.mask));
    out.extend(n.meta.to_le_bytes());
    let normals: &[u16] = bytemuck::cast_slice(&image.world.normals_packed);
    out.extend(normals[node].to_le_bytes());
    let occupied = n.mask.iter().map(|m| m.count_ones() as usize).sum::<usize>();
    if n.has_direct_material() {
        out.extend(n.base.to_le_bytes());
    } else if n.meta & META_LEAF != 0 {
        let materials: &[u8] = bytemuck::cast_slice(&image.world.materials_packed);
        out.extend(n.leaf_payload(materials));
    } else {
        for child in n.base as usize..n.base as usize + occupied { subtree_bytes(image, child, out); }
    }
}

fn stream_to_edit_sites(scene: &Scene, options: &OpenOptions, anchor: [f64; 3], sites: [[i64; 3]; 2]) {
    use std::time::{Duration, Instant};
    use voxel_engine::stream::{StreamInit, Streamer};
    let mut image = scene.build_voxels(options).unwrap();
    let cap = 32768;
    let stream = Streamer::new(StreamInit {
        nodes: image.world.nodes.clone(), normals: bytemuck::cast_slice(&image.world.normals_packed).to_vec(),
        mats_used: image.world.material_count as u32, node_cap: cap, mat_cap: cap * 4,
        trees: scene.build_voxels(options).unwrap().trees, registry: scene.materials().clone(),
        gen_angle: options.gen_angle, built_for: anchor, hysteresis: Some(1.0),
    });
    image.world.nodes.resize(cap as usize, bytemuck::Zeroable::zeroed());
    image.world.materials_packed.resize(cap as usize, 0);
    image.world.normals_packed.resize(cap as usize / 2, 0);
    stream.follow(0, true);
    let mut original = None;
    for site in [sites[0], sites[1], sites[0]] {
        let pos = site.map(|v| v as f64 / 16.);
        stream.set_camera(pos);
        let start = Instant::now();
        loop {
            for packet in stream.drain(usize::MAX) {
                for (i, buf) in [
                    bytemuck::cast_slice_mut::<_, u8>(&mut image.world.nodes),
                    bytemuck::cast_slice_mut::<_, u8>(&mut image.world.materials_packed),
                    bytemuck::cast_slice_mut::<_, u8>(&mut image.world.normals_packed),
                ].into_iter().enumerate() {
                    for &(src, at, n) in &packet.regions[i] {
                        let (src, at, n) = (src as usize, at as usize, n as usize);
                        buf[at..at+n].copy_from_slice(&packet.blob[src..src+n]);
                    }
                }
                if let Some(corners) = packet.corners {
                    for (t, corner) in image.trees.iter_mut().zip(corners) {
                        t.offset = [0, 1, 2].map(|a| t.offset[a] + (t.corner[a] - corner[a]) as f64);
                        t.corner = corner;
                    }
                }
            }
            if stream.settled() && material_at(&image, 0, pos) == Some(STONE) { break; }
            assert!(start.elapsed() < Duration::from_secs(20), "streamed near edit at {pos:?}");
            std::thread::yield_now();
        }
        let next = [pos[0] + 0.0625, pos[1], pos[2]];
        assert_eq!(material_at(&image, 0, next), None);
        if site == sites[0] {
            let mut bytes = Vec::new();
            subtree_bytes(&image, image.trees[0].root as usize, &mut bytes);
            if let Some(ref before) = original { assert_eq!(&bytes, before); }
            original = Some(bytes);
        }
    }
}

#[test]
fn clean_pages_evict_at_distant_sites_while_edits_undo_and_play_are_exact() {
    use voxel_scene::{Change, SimMode};
    // Each site is a written mask and one material exception. Fit exactly one.
    const ONE_PAGE: usize = 1024;
    let dir = std::env::temp_dir().join(format!("lv-paged-edits-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("paged.scene.ron");
    let anchor = [0.0, HEIGHT_M as f64, Z_M as f64];
    let registry = Registry::core();
    std::fs::write(&file, authored_scene(anchor, false).stack().layers()[0].text(Some(&registry))).unwrap();
    let open = || {
        let mut scene = Scene::read(&file, &registry, &Overrides { anchor: Some(anchor), ..Default::default() }).unwrap();
        scene.set_edit_page_budget(ONE_PAGE);
        scene
    };
    let sites = [-1, 1].map(|sign| [sign * DISTANCE_M * 16, HEIGHT_M * 16, Z_M * 16]);
    let next = |p: [i64; 3]| [p[0] + 1, p[1], p[2]];
    let mut first = open();
    first.edit_layer("edits").unwrap().edit(|edits| {
        for site in sites {
            edits.set(site, STONE);
            edits.set(next(site), 0);
        }
    });
    first.save().unwrap();
    drop(first);
    let manifest = dir.join("paged.edits/shapes.ron");
    let original = std::fs::read(&manifest).unwrap();
    {
        let mut both = open();
        both.set_edit_page_budget(5000);
        both.edit_layer("edits").unwrap().read(|edits| {
            for site in [sites[0], sites[1], sites[0]] {
                assert_eq!(edits.get(site), Some(STONE));
                assert_eq!(edits.get(next(site)), Some(0));
            }
            assert_eq!(edits.residency().page_loads, 2);
            assert!(edits.residency().clean_bytes <= 2 * ONE_PAGE);
        });
    }
    let mut scene = open();
    let source = scene.edit_layer("edits").unwrap();
    source.read(|edits| {
        let start = edits.residency();
        assert_eq!((start.clean_bytes, start.packed_bytes, start.payload_read_bytes), (0, 0, 0));
        assert!(start.file_bytes > 0);
        for site in sites {
            let cell = site.map(|v| v.div_euclid(4096) * 4096);
            assert_eq!(edits.put_in(cell, 4096), Some(STONE));
        }
        assert_eq!(edits.residency().page_loads, 0, "coarse material lives in the index");
        assert_eq!(edits.residency().payload_read_bytes, 0);
        for site in [sites[0], sites[1], sites[0]] {
            assert_eq!(edits.get(site), Some(STONE));
            assert_eq!(edits.get(next(site)), Some(0));
            let r = edits.residency();
            assert!(r.clean_bytes > 0 && r.clean_bytes <= ONE_PAGE);
        }
        assert_eq!(edits.residency().page_loads, 3);
    });
    let options = OpenOptions { cache_dir: dir.join("cache"), gen_angle: 0.001, quick: None };
    let built = scene.build_voxels(&options).unwrap();
    for site in sites {
        assert_eq!(material_at(&built, 1, site.map(|v| v as f64 / 16.)), Some(STONE));
    }
    stream_to_edit_sites(&scene, &options, anchor, sites);
    let target = next(sites[0]);
    let undo = scene.apply(Change::Voxels { layer: "edits".into(), brush: Shape::Box { lo: target, hi: target }, material: "stone".into() }).unwrap();
    assert_eq!(source.read(|e| e.residency().writable_chunks), 1);
    source.read(|e| { assert_eq!(e.get(sites[1]), Some(STONE)); assert_eq!(e.get(target), Some(STONE)); });
    let before_save = source.read(|e| e.residency().page_loads);
    assert_eq!(scene.save().unwrap().iter().filter(|p| p.extension().is_some_and(|e| e == "lvr")).count(), 1);
    assert_eq!(source.read(|e| e.residency().page_loads), before_save);
    scene.session(SimMode::Stepped).unwrap();
    scene.voxels().unwrap().edit(|e| e.set(target, 0));
    scene.stop().unwrap();
    assert_eq!(source.read(|e| e.get(target)), Some(STONE));
    scene.apply(undo).unwrap();
    scene.save().unwrap();
    assert_eq!(std::fs::read(manifest).unwrap(), original);
    let reopened = open();
    for site in sites {
        reopened.edit_layer("edits").unwrap().read(|e| {
            assert_eq!(e.get(site), Some(STONE));
            assert_eq!(e.get(next(site)), Some(0));
        });
    }
    let cleared = sites[1];
    let undo = scene.apply(Change::Voxels { layer: "edits".into(), material: "air".into(),
        brush: Shape::Box { lo: cleared.map(|v| v - 1), hi: cleared.map(|v| v + 90) } }).unwrap();
    assert!(scene.save().unwrap().iter().all(|p| !p.extension().is_some_and(|e| e == "lvr")));
    let removed = open();
    removed.edit_layer("edits").unwrap().read(|e| {
        assert_eq!(e.size().0, 1, "the last sparse chunk removed from its region stays gone on reopen");
        assert_eq!(e.get(cleared), Some(0));
        assert_eq!(e.get(sites[0]), Some(STONE));
    });
    scene.apply(undo).unwrap();
    scene.save().unwrap();
    assert_eq!(std::fs::read(dir.join("paged.edits/shapes.ron")).unwrap(), original);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_live_far_edit_updates_the_uploaded_buffers_and_stop_removes_it() {
    use std::time::{Duration, Instant};
    use voxel_engine::stream::{StreamInit, Streamer};
    use voxel_scene::SimMode;

    let anchor = [0.0, HEIGHT_M as f64, Z_M as f64];
    let mut scene = authored_scene(anchor, false);
    let cache = std::env::temp_dir().join(format!("longvoxel-live-landmark-{}", std::process::id()));
    let opts = OpenOptions { cache_dir: cache.clone(), gen_angle: 0.001, quick: None };
    let mut image = scene.build_voxels(&opts).unwrap();
    let cap = 32768;
    let stream = Streamer::new(StreamInit {
        nodes: image.world.nodes.clone(),
        normals: bytemuck::cast_slice(&image.world.normals_packed).to_vec(),
        mats_used: image.world.material_count as u32,
        node_cap: cap, mat_cap: cap * 4,
        trees: scene.build_voxels(&opts).unwrap().trees,
        registry: scene.materials().clone(), gen_angle: opts.gen_angle,
        built_for: anchor, hysteresis: Some(1.0),
    });
    image.world.nodes.resize(cap as usize, bytemuck::Zeroable::zeroed());
    image.world.materials_packed.resize(cap as usize, 0);
    let far_materials = |image: &mut Built| {
        let start = Instant::now();
        loop {
            stream.set_camera(anchor);
            for packet in stream.drain(usize::MAX) {
                for (i, dst) in [
                    bytemuck::cast_slice_mut::<_, u8>(&mut image.world.nodes),
                    bytemuck::cast_slice_mut::<_, u8>(&mut image.world.materials_packed)
                ].into_iter().enumerate() {
                    for &(src, at, len) in &packet.regions[i] {
                        let (src, at, len) = (src as usize, at as usize, len as usize);
                        dst[at..at+len].copy_from_slice(&packet.blob[src..src+len]);
                    }
                }
            }
            if stream.settled() { break; }
            assert!(start.elapsed() < Duration::from_secs(20), "far tree did not settle");
            std::thread::sleep(Duration::from_millis(1));
        }
        [-DISTANCE_M, DISTANCE_M].map(|x| material_at(image, 1, [x as f64, HEIGHT_M as f64, Z_M as f64]))
    };
    let tower = |x: i64| Shape::Box {
        lo: [x - 256, HEIGHT_M - 512, Z_M - 256].map(|m| 16*m),
        hi: [x + 256, HEIGHT_M + 512, Z_M + 256].map(|m| 16*m-1),
    };
    let add = |scene: &Scene, shape| {
        let (lo, hi) = scene.voxels().unwrap().edit(|l| l.fill(shape, STONE));
        stream.rebuild_world(lo, hi);
    };
    assert_eq!(far_materials(&mut image), [None, None]);
    add(&scene, tower(-DISTANCE_M));
    assert_eq!(far_materials(&mut image), [Some(STONE), None]);
    scene.session(SimMode::Stepped).unwrap();
    let old_writer = scene.voxels().unwrap();
    add(&scene, tower(DISTANCE_M));
    assert_eq!(far_materials(&mut image), [Some(STONE); 2]);
    for (lo, hi) in scene.stop().unwrap() { stream.rebuild_world(lo, hi); }
    old_writer.edit(|l| l.fill(tower(DISTANCE_M), STONE));
    assert_eq!(far_materials(&mut image), [Some(STONE), None]);
    std::fs::remove_dir_all(cache).unwrap();
}

/// The two cameras look horizontally in opposite directions, in weather
/// clear enough to see the silhouettes. Both draw the normal lit scene.
#[test]
#[ignore = "requires a Vulkan device and the GPU measurement slot"]
fn authored_towers_are_visible_on_screen_from_204_km() {
    compare_saved_towers("edit", DISTANCE_M);
}

#[test]
#[ignore = "requires a Vulkan device and the GPU measurement slot"]
fn authored_towers_are_visible_on_screen_from_409_km() {
    compare_saved_towers("edit-409km", 409_600);
}

fn compare_saved_towers(label: &str, distance_m: i64) {
    use Skyline::{Empty, Reopened, Tower};
    compare_skylines(label, &[Empty, Tower, Reopened], |dir, anchor, stage| {
        let file = dir.join("landmark.scene.ron");
        let reg = Registry::core();
        if stage == Empty {
            let scene = authored_scene(anchor, false);
            std::fs::write(&file, scene.stack().layers()[0].text(Some(&reg))).unwrap();
        } else if stage == Reopened {
            reassign_stone(&file);
        }
        let mut scene = Scene::read(&file, &reg, &Overrides { anchor: Some(anchor), ..Default::default() }).unwrap();
        if stage == Tower {
            add_towers(&scene, distance_m);
            assert!(scene.save().unwrap().iter().any(|path| path.extension().is_some_and(|ext| ext == "lvr")));
        }
        scene
    });
}

#[derive(Clone, Copy, PartialEq)]
enum Skyline { Empty, Tower, Reopened }

fn compare_skylines(label: &str, stages: &[Skyline], scene_for: impl Fn(&Path, [f64; 3], Skyline) -> Scene) {
    use voxel_engine::gpu::Gpu;
    use voxel_engine::gpu_world::GpuWorld;
    use voxel_engine::headless::{save_png, HeadlessRenderer};
    use voxel_engine::types::{Camera, FrameSetup};

    let (width, height) = (2560u32, 1440u32);
    let cache = std::env::temp_dir().join(format!("longvoxel-landmark-image-{label}-{}", std::process::id()));
    std::fs::create_dir(&cache).unwrap();
    let opts = OpenOptions { cache_dir: cache.clone(), gen_angle: 0.001, quick: None };
    let anchor = [0.0, HEIGHT_M as f64, Z_M as f64];
    let mut gpu = Gpu::new(false).unwrap();
    let mut skies = Vec::new();
    let mut before_save: [Vec<u8>; 2] = Default::default();
    for &stage in stages {
        let scene = scene_for(&cache, anchor, stage);
        let built = scene.build_voxels(&opts).unwrap();
        let world = GpuWorld::new(&mut gpu, &built.world, 64, 256).unwrap();
        for (view, yaw_deg) in [("east", 0f32), ("west", 180f32)] {
            let mut renderer = HeadlessRenderer::new(&mut gpu, width, height).unwrap();
            renderer.inner.bind_world(&gpu, &world.nodes, &world.mats, &world.normals, built.info);
            renderer.inner.set_materials(&mut gpu, scene.materials()).unwrap();
            let mut env = scene.env();
            env.haze = 0.0;
            renderer.inner.set_environment(env);
            let mut setup = FrameSetup {
                camera: Camera { pos: glam::DVec3::from_array(anchor), yaw: yaw_deg.to_radians(), pitch: 0.0, fov_y: 60f32.to_radians() },
                lod_bias: 1.0, beam: false, debug: 0.0, checkerboard: false, quarter: false, eighth: false, sixteenth: false,
                temporal_start: true, eye_submerged: false, clearance_vox: 0.0, time_s: 0.0,
            };
            for tick in 0..16 {
                setup.time_s = tick as f64 / 250.0;
                renderer.render(&gpu, &setup).unwrap();
            }
            let rgba = renderer.read_pixels(&gpu).unwrap();
            if let Some(output) = std::env::var_os("LV_LANDMARK_IMAGES") {
                let path = Path::new(&output);
                let path = if label == "edit" { path.to_owned() } else { path.join(label) };
                std::fs::create_dir_all(&path).unwrap();
                let content = match stage { Skyline::Empty => "sky", Skyline::Tower => "tower", Skyline::Reopened => "reopened" };
                save_png(&path.join(format!("{view}_{content}.png")), width, height, &rgba).unwrap();
            }
            renderer.destroy(&mut gpu);
            if stage == Skyline::Empty {
                skies.push(rgba);
                continue;
            }
            let direction = usize::from(view == "west");
            let sky = &skies[direction];
            let mut pixels = 0;
            let mut strongest = 0;
            let mut bounds = [width, height, 0, 0];
            for (i, (a, b)) in rgba.chunks_exact(4).zip(sky.chunks_exact(4)).enumerate() {
                let difference = (0..3).map(|c| a[c].abs_diff(b[c])).max().unwrap();
                if difference < 3 { continue; }
                pixels += 1;
                strongest = strongest.max(difference);
                let x = i as u32 % width;
                let y = i as u32 / width;
                bounds = [bounds[0].min(x), bounds[1].min(y), bounds[2].max(x), bounds[3].max(y)];
            }
            let source = if stage == Skyline::Reopened { "reopened" } else { label };
            eprintln!("{source} {view}: {pixels} pixels differ by at least 3/255, peak {strongest}/255, bounds {bounds:?}");
            assert!(pixels >= 4, "{view}: visible silhouette");
            assert!(bounds[0] >= width/2 - 16 && bounds[2] <= width/2 + 16, "{view}: projected width");
            assert!(bounds[1] >= height/2 - 16 && bounds[3] <= height/2 + 16, "{view}: projected height");
            if stage == Skyline::Reopened {
                assert!(rgba == before_save[direction], "{view}: changed image after material reassignment and reopen");
            } else {
                before_save[direction] = rgba;
            }
        }
        world.destroy(&mut gpu);
    }
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn brush_group_undo_and_redo_restore_the_packed_trees_and_saved_files() {
    use voxel_scene::{Change, IdText};
    let anchor = [0., HEIGHT_M as f64, Z_M as f64];
    let dir = std::env::temp_dir().join(format!("lv-brush-group-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("brush.scene.ron");
    let template = authored_scene(anchor, false);
    std::fs::write(&file, template.stack().layers()[0].text(Some(template.registry()))).unwrap();
    let open = || Scene::read(&file, &Registry::core(), &Overrides { anchor: Some(anchor), ..Default::default() }).unwrap();
    let options = OpenOptions { cache_dir: dir.join("cache"), gen_angle: 0.001, quick: None };
    let packed = |scene: &Scene| {
        let built = scene.build_voxels(&options).unwrap();
        (bytemuck::cast_slice::<_, u8>(&built.world.nodes).to_vec(), built.world.materials_packed, built.world.normals_packed)
    };
    let brush = |bounds, material: &str| Change::Voxels { layer: "edits".into(), brush: bounds, material: material.into() };
    let wall = |at| Shape::Box { lo: [at, HEIGHT_M * 16 - 100, Z_M * 16 - 100], hi: [at + 128, HEIGHT_M * 16 + 100, Z_M * 16 + 100] };
    let mut scene = open();
    let original = packed(&scene);
    let stroke = Change::Group(vec![
        Change::Rename { id: IdText("start".into()), name: "watchtower".into() },
        brush(wall(0), "stone"),
        brush(wall(-DISTANCE_M * 16), "stone"),
    ]);
    assert!(scene.apply(Change::Group(vec![stroke.clone(), brush(wall(50), "missing")])).is_err());
    assert!(scene.save().unwrap().is_empty());
    assert!(scene.take_placement_boxes().is_empty());
    assert_eq!(packed(&scene), original);
    let undo = scene.apply(stroke).unwrap();
    assert_eq!(scene.take_placement_boxes().len(), 2);
    let painted = packed(&scene);
    assert_ne!(painted, original);
    scene.save().unwrap();
    assert_eq!(packed(&open()), painted);
    let manifest = dir.join("brush.edits/shapes.ron");
    let saved = std::fs::read(&manifest).unwrap();
    let saved_scene = std::fs::read(&file).unwrap();
    let redo = scene.apply(undo).unwrap();
    assert_eq!(scene.take_placement_boxes().len(), 2);
    assert_eq!(packed(&scene), original);
    scene.save().unwrap();
    assert_eq!(packed(&open()), original);
    scene.apply(redo).unwrap();
    scene.save().unwrap();
    assert_eq!(std::fs::read(manifest).unwrap(), saved);
    assert_eq!(std::fs::read(&file).unwrap(), saved_scene);
    assert_eq!(packed(&open()), painted);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Two RON-authored facades each span 512 by 1,024 metres. Their repeated
/// 64 m panels share one thin model file with a corner pivot. The parent
/// rotation turns that local XY grid towards the camera.
#[test]
#[ignore = "requires a Vulkan device and the GPU measurement slot"]
fn reopened_file_models_change_the_skyline_from_204_km() {
    compare_saved_facades("placed", DISTANCE_M);
}

#[test]
#[ignore = "requires a Vulkan device and the GPU measurement slot"]
fn reopened_file_models_change_the_skyline_from_409_km() {
    compare_saved_facades("placed-409km", 409_600);
}

fn compare_saved_facades(label: &str, distance_m: i64) {
    use voxel_engine::material::{Material, MaterialRegistry};
    use voxel_engine::place::VoxelModel;
    use voxel_scene::{Change, Record};
    compare_skylines(label, &[Skyline::Empty, Skyline::Tower, Skyline::Reopened], |dir, anchor, stage| {
        let file = dir.join("facades.scene.ron");
        if stage == Skyline::Empty {
            let text = r#"(
            format: 1, name: "facades", role: Scene,
            defs: {
                "world": { "main": (voxel_m: 0.0625, depth: 5, block: 16, place_seed: 1,
                    far: Some((depth: 8, voxel_m: 16.0))) },
                "material": { "stone": (id: 2, look: Hard(albedo: (0.3, 0.29, 0.27))) },
                "layer": {
                    "ground": (is: Generator(kind: "core:flat", with: (top_m: -1000000.0, surface: "stone"))),
                    "props": (is: Placed(by: List)),
                },
                "model": { "panel": (from: File("panel.lvm")) },
            },
            entities: [
                (id: "start", parts: { "Spawn": (), "View": (fov_deg: 60.0),
                  "Transform": (at: (0.0, 1024.0, 32.0)) }),
            ], )"#;
            std::fs::write(&file, text).unwrap();
            let mut materials = MaterialRegistry::new();
            materials.set(11, "stone", Material::hard([0.3, 0.29, 0.27], 0., 0.));
            let panel = VoxelModel::from_fn([1024, 1024, 1], 16, |_, _, _| 11)
                .with_pivot([0.; 3]).unwrap();
            panel.write_lvm(&materials, std::fs::File::create(dir.join("panel.lvm")).unwrap()).unwrap();
        } else if stage == Skyline::Reopened {
            reassign_stone(&file);
        }
        let mut scene = Scene::read(&file, &Registry::core(), &Overrides { anchor: Some(anchor), ..Default::default() }).unwrap();
        if stage == Skyline::Tower {
            let add = |text: String| Change::Add(ron::from_str::<Record>(&text).unwrap());
            let mut changes = Vec::new();
            for (id, x) in [("east", distance_m), ("west", -distance_m)] {
                changes.push(add(format!(r#"(id: "{id}", parts: {{ "Transform": (at: ({x}.0, 512.0, 288.0), rot: Yaw(90.0)) }})"#)));
                for y in 0..16 {
                    for u in 0..8 {
                        let (sx, sy) = (u * 64, y * 64);
                        changes.push(add(format!(r#"(id: "{id}.{u}.{y}", parent: Some("{id}"), parts: {{ "Placed": (layer: "props", model: "panel"), "Transform": (at: ({sx}.0, {sy}.0, 0.0)) }})"#)));
                    }
                }
            }
            scene.apply(Change::Group(changes)).unwrap();
            assert!(scene.save().unwrap().contains(&file));
        }
        scene
    });
}

/// At two million metres a world-space float32 cannot distinguish adjacent
/// 6.25 cm voxels. Translate the camera and target together, then compare the
/// actual GPU silhouettes against the same two views close to the origin.
#[test]
#[ignore = "requires Vulkan"]
fn a_reopened_single_voxel_renders_at_subvoxel_camera_offsets_at_signed_2000_km(
) -> anyhow::Result<()> {
    use glam::DVec3;
    use voxel_engine::{
        gpu::Gpu,
        gpu_world::GpuWorld,
        headless::HeadlessRenderer,
        types::{Camera, FrameSetup},
    };
    use voxel_scene::Change;
    const W: usize = 321;
    const H: usize = 181;
    let dir = std::env::temp_dir().join(format!("lv-local-edit-images-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("sparse.scene.ron");
    let sites = [0i64, -2_000_000, 2_000_000].map(|x| [16 * x + 1, 192, 16 * (-x) + 3]);
    let eye = |cell: [i64; 3]| {
        let centre = cell.map(|v| (v as f64 + 0.5) / 16.);
        [centre[0] - 0.53125, centre[1], centre[2]]
    };
    let base = authored_scene(eye(sites[0]), false);
    let reg = Registry::core();
    std::fs::write(&path, base.stack().layers()[0].text(Some(&reg)))?;
    let open = |pos| {
        Scene::read(
            &path,
            &reg,
            &Overrides {
                anchor: Some(pos),
                ..Default::default()
            },
        )
    };
    let opts = OpenOptions {
        cache_dir: dir.join("cache"),
        gen_angle: 0.001,
        quick: None,
    };
    let mut gpu = Gpu::new(false)?;
    let mut image_pair = |scene: &Scene, pos: [f64; 3]| -> anyhow::Result<Vec<Vec<u8>>> {
        let built = scene.build_voxels(&opts)?;
        let world = GpuWorld::new(&mut gpu, &built.world, 64, 256)?;
        let result = (|| {
            let mut images = Vec::new();
            for dz in [0., 0.0625] {
                let mut renderer = HeadlessRenderer::new(&mut gpu, W as u32, H as u32)?;
                let capture = (|| -> anyhow::Result<_> {
                    renderer.inner.bind_world(
                        &gpu,
                        &world.nodes,
                        &world.mats,
                        &world.normals,
                        built.info,
                    );
                    renderer.inner.set_materials(&mut gpu, scene.materials())?;
                    renderer.inner.set_environment(scene.env());
                    let mut frame = FrameSetup {
                        camera: Camera {
                            pos: DVec3::from_array(pos) + DVec3::Z * dz,
                            yaw: 0.,
                            pitch: 0.,
                            fov_y: 60f32.to_radians(),
                        },
                        lod_bias: 1.,
                        beam: false,
                        debug: 8.,
                        checkerboard: false,
                        quarter: false,
                        eighth: false,
                        sixteenth: false,
                        temporal_start: false,
                        eye_submerged: false,
                        clearance_vox: 0.,
                        time_s: 0.,
                    };
                    for tick in 0..4 {
                        frame.time_s = tick as f64 / 250.;
                        renderer.render(&gpu, &frame)?;
                    }
                    Ok(renderer.read_pixels(&gpu)?)
                })();
                renderer.destroy(&mut gpu);
                images.push(capture?);
            }
            Ok(images)
        })();
        world.destroy(&mut gpu);
        result
    };
    let mut scene = open(eye(sites[0]))?;
    let sky = image_pair(&scene, eye(sites[0]))?;
    for cell in sites {
        scene.apply(Change::Voxels {
            layer: "edits".into(),
            brush: Shape::Box { lo: cell, hi: cell },
            material: "stone".into(),
        })?;
    }
    scene.save()?;
    drop(scene);
    reassign_stone(&path);
    let mut reference = None;
    for cell in sites {
        let pos = eye(cell);
        let images = image_pair(&open(pos)?, pos)?;
        let mut masks = Vec::new();
        for (offset, (image, empty)) in images.iter().zip(&sky).enumerate() {
            let mask: Vec<_> = image
                .chunks_exact(4)
                .zip(empty.chunks_exact(4))
                .map(|(a, b)| (0..3).any(|c| a[c].abs_diff(b[c]) >= 8))
                .collect();
            let changed = mask.iter().filter(|&&p| p).count();
            assert!(
                (250..550).contains(&changed),
                "a 6.25 cm cell seen from 0.5 m, got {changed} pixels"
            );
            assert_eq!(
                mask[W / 2 + (H / 2) * W],
                offset == 0,
                "centre ray at {pos:?}, offset {offset}"
            );
            eprintln!("cell {cell:?}, strafe {offset} voxel: {changed} foreground pixels");
            masks.push(mask);
        }
        if let Some(expected) = reference.as_ref() {
            assert!(
                &masks == expected,
                "translation changed a single-voxel silhouette at {pos:?}"
            );
        } else {
            reference = Some(masks);
        }
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
