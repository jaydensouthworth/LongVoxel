//! The shipped yard and its stored edit shapes, through the scene and simulation APIs.
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use voxel_engine::edit::{EditLayer, Shape};
use voxel_engine::stream::{StreamInit, Streamer};
use voxel_scene::{OpenOptions, Overrides, Project, Registry, Scene, SimMode};
use voxel_sim::{fluid::Flow, voxels::WorldVoxels};

const LO: [i64; 3] = [8256, 496, 8128];
const HI: [i64; 3] = [8351, 511, 8223];
const WATER_TOP: i64 = 507;

struct Fixture(PathBuf);

impl Fixture {
    fn new(name: &str, standing: bool, split: bool) -> Self {
        let yard = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))
            .unwrap()
            .scene("yard");
        let dir = std::env::temp_dir().join(format!("lv-yard-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fixture = Self(dir);
        let mut text = std::fs::read_to_string(&yard).unwrap();
        if standing {
            text = text.replace("standing: false", "standing: true");
        }
        if split {
            let row = r#"            "built": (is: Edits(store: "built.edits", ground: false, standing: false)),"#;
            let second = r#"            "water": (is: Edits(store: "water.edits", ground: false, standing: false)),"#;
            text = text.replace(row, &format!("{row}\n{second}"));
        }
        std::fs::write(fixture.0.join("yard.scene.ron"), text).unwrap();
        let src = yard.parent().unwrap().join("built.edits/shapes.ron");
        if split {
            let original = Scene::read(&yard, &Registry::core(), &Overrides::default()).unwrap();
            let shapes = original
                .edit_layer("built")
                .unwrap()
                .read(|l| l.stored_shapes());
            assert_eq!(shapes.len(), 2);
            let mut scene = fixture.open();
            for (row, shape) in ["built", "water"].into_iter().zip(shapes) {
                let single = EditLayer::from_records(&[shape], &Default::default()).unwrap();
                scene.edit_layer(row).unwrap().edit(|layer| *layer = single);
            }
            assert_eq!(scene.save().unwrap().len(), 2);
        } else {
            let dst = fixture.0.join("built.edits");
            std::fs::create_dir_all(&dst).unwrap();
            std::fs::copy(src, dst.join("shapes.ron")).unwrap();
        }
        fixture
    }

    fn open(&self) -> Scene {
        Scene::read(
            &self.0.join("yard.scene.ron"),
            &Registry::core(),
            &Overrides::default(),
        )
        .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn count_water(voxels: &mut WorldVoxels, lo: [i64; 3], hi: [i64; 3]) -> usize {
    let mut n = 0;
    voxels.liquid_in(lo, hi, |_| n += 1);
    n
}

#[test]
fn reopened_yard_pond_conserves_its_water_and_a_standing_pond_refills_the_dig() {
    for standing in [false, true] {
        let fixture = Fixture::new(
            if standing { "standing" } else { "finite" },
            standing,
            false,
        );
        let mut scene = fixture.open();
        let built = scene.edit_layer("built").unwrap();
        let water = scene.materials().id("water").unwrap();
        let at = scene
            .typed::<voxel_scene::kinds::Transform>(scene.id("pond.spring").unwrap())
            .unwrap()
            .at
            .map(|x| (x * 16.).floor() as i64);
        assert_eq!(built.voxel(at), water);
        assert_eq!(built.voxel([at[0], WATER_TOP + 1, at[2]]), 0);
        assert_eq!(
            built.voxel([at[0], LO[1] - 1, at[2]]),
            scene.materials().id("stone").unwrap()
        );
        assert_eq!(
            built.voxel([HI[0] + 1, HI[1], at[2]]),
            scene.materials().id("turf").unwrap()
        );
        // Saving the freshly loaded records must preserve the shipped probe and bytes.
        built.edit(|_| ());
        assert!(scene.save().unwrap().is_empty());
        scene.session(SimMode::Stepped).unwrap();
        let session = scene.voxels().unwrap();
        assert_eq!(session.read(|l| session.standing_at(l, at)), standing);
        // Advance only the voxel liquid. This isolates the authored volume from
        // the yard's independent 20 L/s spring and surface-sheet exchange.
        let sim = scene.simulation().unwrap().sim;
        let mut voxels = sim.world.resource_mut::<WorldVoxels>();
        let mut flow = sim.world.resource_mut::<Flow>();
        let authored = count_water(&mut voxels, LO, HI);
        assert_eq!(authored, 96 * 12 * 96);
        let dig_lo = [HI[0] + 1, LO[1], at[2]];
        let dig_hi = [HI[0] + 4, LO[1] + 3, at[2] + 3];
        session.edit(|l| {
            l.fill(
                Shape::Box {
                    lo: dig_lo,
                    hi: dig_hi,
                },
                0,
            )
        });
        voxels.forget(dig_lo, dig_hi);
        flow.disturbed(&mut voxels, dig_lo, dig_hi);
        for _ in 0..2000 {
            if flow.awake() == 0 {
                break;
            }
            flow.step(&mut voxels, None);
        }
        assert_eq!(flow.awake(), 0, "excavation did not settle");
        let dug = count_water(&mut voxels, dig_lo, dig_hi);
        let total = dug + count_water(&mut voxels, LO, HI);
        assert!(dug > 0);
        assert_eq!(total, authored + if standing { 64 } else { 0 });
        assert_eq!(flow.made() > 0, standing);
    }
}

#[test]
#[ignore = "CPU timing of the shipped yard and its streamer; run in release, RAYON_NUM_THREADS=2"]
fn time_one_and_two_nonempty_edit_layers() {
    let fixtures = [
        Fixture::new("time-one", false, false),
        Fixture::new("time-two", false, true),
    ];
    let scenes = fixtures.each_ref().map(Fixture::open);
    let mut reference = None;
    let mut times = [Vec::new(), Vec::new()];
    for pass in 0..6 {
        for which in [pass % 2, 1 - pass % 2] {
            let scene = &scenes[which];
            let opts = OpenOptions {
                cache_dir: fixtures[which].0.join("cache"),
                gen_angle: 0.004,
                quick: None,
            };
            let start = Instant::now();
            let built = scene.build_voxels(&opts).unwrap();
            let build_ms = start.elapsed().as_secs_f64() * 1000.;
            let w = built.world;
            let image = (
                bytemuck::cast_slice::<_, u8>(&w.nodes).to_vec(),
                w.materials_packed,
                w.normals_packed,
            );
            if let Some(same) = &reference {
                assert!(
                    same == &image,
                    "one and two layers must produce identical initial tree buffers"
                );
            }
            let stream = Streamer::new(StreamInit {
                node_cap: (w.nodes.len() as u32 * 4).max(32768),
                mat_cap: (w.material_count as u32 * 4).max(32768),
                nodes: w.nodes,
                normals: bytemuck::cast_slice(&image.2).to_vec(),
                mats_used: w.material_count as u32,
                trees: built.trees,
                registry: scene.materials().clone(),
                gen_angle: opts.gen_angle,
                built_for: scene.anchor(),
                hysteresis: Some(1.),
            });
            reference.get_or_insert(image);
            let drain = || {
                let timeout = Instant::now() + Duration::from_secs(60);
                loop {
                    stream.drain(usize::MAX);
                    if stream.settled() {
                        break;
                    }
                    assert!(Instant::now() < timeout, "streamer did not settle");
                    std::thread::sleep(Duration::from_micros(250));
                }
            };
            stream.set_camera(scene.anchor());
            drain();
            let start = Instant::now();
            for at in [[519., 34., 511.], [540., 35., 524.], scene.anchor()] {
                stream.set_camera(at);
                drain();
            }
            let stream_ms = start.elapsed().as_secs_f64() * 1000.;
            assert!(stream.stats().refined.load(Ordering::Relaxed) > 0);
            assert_eq!(stream.stats().out_of_space.load(Ordering::Relaxed), 0);
            if pass > 0 {
                times[which].push((build_ms, stream_ms));
            }
        }
    }
    for (which, samples) in times.iter().enumerate() {
        eprintln!(
            "{} nonempty layers, paired (build ms, stream ms): {samples:.2?}",
            which + 1
        );
    }
}
