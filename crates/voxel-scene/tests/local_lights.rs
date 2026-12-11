//! Vulkan acceptance for authored point lights in the ordinary lit pass.
mod common;
use anyhow::Result;
use glam::DVec3;
use std::path::Path;
use voxel_engine::edit::Shape;
use voxel_engine::gpu::Gpu;
use voxel_engine::gpu_world::GpuWorld;
use voxel_engine::headless::{save_png, HeadlessRenderer};
use voxel_engine::types::{Camera, FrameSetup};
use voxel_scene::kinds::Transform;
use voxel_scene::{Change, IdText, Layer, OpenOptions, Overrides, Registry, Scene, Stack, Target};

const WIDTH: u32 = 384;
const HEIGHT: u32 = 240;

fn room(x: i64, z: i64) -> Result<Scene> {
    let registry = Registry::core();
    let camera = [x as f64, 4., z as f64];
    let over = Overrides {
        anchor: Some(camera),
        ..Default::default()
    };
    let text = format!(
        r#"(
        format:1, name:"lamp-room", role:Scene,
        defs:{{
            "world":{{"main":(voxel_m:0.0625,depth:5,block:16)}},
            "material":{{"plaster":(id:1,look:Hard(albedo:(0.65,0.65,0.65),vary:0.0,drift:0.0))}},
            "layer":{{"base":(is:Generator(kind:"core:flat",with:(top_m:-10000.,surface:"plaster")))}},
        }},
        entities:[
            (id:"camera",parts:{{"Transform":(at:({x}.0,4.0,{z}.0)),"Spawn":(),"View":()}}),
            (id:"rig",parts:{{"Transform":(at:({x}.0,0.0,{z}.0))}}),
            (id:"lamp",off:true,parent:Some("rig"),parts:{{
                "Transform":(at:(5.0,4.0,2.0)),
                "Light":(color:(1.0,0.20,0.025),intensity:48.0,radius_m:6.5),
            }}),
        ],
    )"#
    );
    let layer = Layer::parse(Path::new("lamp-room.scene.ron"), &text)?;
    let scene = Scene::of(
        Stack::open_layer(layer, &registry, &over)?,
        &registry,
        &over,
    )?;
    scene.voxels()?.edit(|edits| {
        // Half-open local metre bounds around the fixed camera. The baffle
        // blocks the mirrored lamp-to-centre ray, clear of the camera ray.
        for (lo, hi) in [
            ([-2., 0., -8.], [9., 1., 8.]),
            ([-2., 8., -8.], [9., 9., 8.]),
            ([-2., 1., -8.], [-1., 8., 8.]),
            ([8., 1., -8.], [8.0625, 8., 8.]),
            ([-1., 1., -8.], [8., 8., -7.5]),
            ([-1., 1., 7.5], [8., 8., 8.]),
            ([6.375, 1., -1.5], [6.625, 7., -0.5]),
            ([4.875, 2.375, -1.5], [5.875, 2.625, -0.5]),
        ] {
            let grid = |p: [f64; 3]| {
                [
                    x * 16 + (p[0] * 16.) as i64,
                    (p[1] * 16.) as i64,
                    z * 16 + (p[2] * 16.) as i64,
                ]
            };
            edits.fill(
                Shape::Box {
                    lo: grid(lo),
                    hi: grid(hi).map(|n| n - 1),
                },
                1,
            );
        }
    });
    Ok(scene)
}

fn patch(image: &[u8], x: u32, centre_y: u32) -> [f64; 3] {
    let mut sums = [0u32; 3];
    for y in centre_y - 3..=centre_y + 3 {
        for u in x - 3..=x + 3 {
            let i = 4 * (y * WIDTH + u) as usize;
            for c in 0..3 {
                sums[c] += u32::from(image[i + c]);
            }
        }
    }
    sums.map(|v| f64::from(v) / 49.)
}

fn image(
    gpu: &mut Gpu,
    renderer: &mut HeadlessRenderer,
    setup: &FrameSetup,
    scene: &Scene,
    tag: &str,
) -> Result<[[f64; 3]; 3]> {
    renderer
        .inner
        .set_local_lights(gpu, scene.local_lights().1)?;
    // Give the everyday lighting cache and temporal colour history time
    // to replace the preceding state. Both the camera and world stay still.
    for _ in 0..192 {
        renderer.render(gpu, setup)?;
    }
    let rgba = renderer.read_pixels(gpu)?;
    if let Some(path) = std::env::var_os("LV_LOCAL_LIGHT_IMAGES") {
        let path = Path::new(&path);
        std::fs::create_dir_all(path)?;
        save_png(&path.join(format!("{tag}.png")), WIDTH, HEIGHT, &rgba)?;
    }
    // The centre sees the front wall eight metres ahead. The second patch
    // sees the same wall six metres to its left, beyond this lamp's radius.
    let outside = (f64::from(WIDTH) / 2.
        - 6. / 8. * f64::from(HEIGHT) / (2. * (30f64.to_radians()).tan()))
    .round() as u32;
    // A floor point at x=5.75 m is below the same camera. A small second
    // baffle shadows it only when the lamp is mirrored to z=-2 m.
    let floor_y = (f64::from(HEIGHT) / 2.
        + 3. / 5.75 * f64::from(HEIGHT) / (2. * (30f64.to_radians()).tan()))
    .round() as u32;
    let channels = [
        patch(&rgba, WIDTH / 2, HEIGHT / 2),
        patch(&rgba, WIDTH / 2, floor_y),
        patch(&rgba, outside, HEIGHT / 2),
    ];
    eprintln!(
        "{tag} wall {:?}, floor {:?}, outside {:?}",
        channels[0], channels[1], channels[2]
    );
    Ok(channels)
}

fn check_site(gpu: &mut Gpu, x: i64, z: i64, site: &str, cache: &Path) -> Result<()> {
    let mut scene = room(x, z)?;
    let built = scene.build_voxels(&OpenOptions {
        cache_dir: cache.into(),
        gen_angle: 0.001,
        quick: None,
    })?;
    for dz in [-6., 0., 1.] {
        assert_eq!(
            common::material(&built, 0, [x as f64 + 8.03, 4., z as f64 + dz]),
            Some(1),
            "receiver at {site} {dz}"
        );
        assert_eq!(
            common::material(&built, 0, [x as f64 + 7.95, 4., z as f64 + dz]),
            None
        );
    }
    let world = GpuWorld::new(gpu, &built.world, 64, 256)?;
    let mut renderer = HeadlessRenderer::new(gpu, WIDTH, HEIGHT)?;
    renderer
        .inner
        .bind_world(gpu, &world.nodes, &world.mats, &world.normals, built.info);
    renderer.inner.set_materials(gpu, scene.materials())?;
    let mut env = scene.env();
    env.sun_intensity = 0.;
    env.haze = 0.;
    renderer.inner.set_environment(env);
    let setup = FrameSetup {
        camera: Camera {
            pos: DVec3::new(x as f64, 4., z as f64),
            yaw: 0.,
            pitch: 0.,
            fov_y: 60f32.to_radians(),
        },
        lod_bias: 1.,
        beam: false,
        debug: 0.,
        checkerboard: false,
        quarter: false,
        eighth: false,
        sixteenth: false,
        temporal_start: true,
        eye_submerged: false,
        clearance_vox: 0.,
        time_s: 0.,
    };
    let rig = IdText("rig".into()).id()?;
    let switch = |off| Change::SetOff {
        target: Target::Entity(IdText("lamp".into())),
        off,
    };
    let pose = |dz: i64| Transform {
        at: [x as f64, 0., (z + dz) as f64],
        ..Default::default()
    };
    let mut capture = |scene: &Scene, state: &str| {
        image(
            gpu,
            &mut renderer,
            &setup,
            scene,
            &format!("{site}-{state}"),
        )
    };
    assert!(scene.local_lights().1.is_empty());
    let dark = capture(&scene, "dark")?;
    scene.apply(switch(false))?;
    let lit = capture(&scene, "lit")?;
    scene.set(rig, &pose(-4))?;
    assert_eq!(
        scene.local_lights().1[0].position,
        [(x + 5) as f64, 4., (z - 2) as f64]
    );
    let blocked = capture(&scene, "blocked")?;
    scene.set(rig, &pose(20))?;
    let distant = capture(&scene, "out-of-range")?;
    scene.set(rig, &pose(0))?;
    let relit = capture(&scene, "relit")?;
    scene.apply(switch(true))?;
    let off = capture(&scene, "off")?;
    renderer.destroy(gpu);
    world.destroy(gpu);
    // Mean encoded RGB over the same 49 neutral plaster pixels in every state.
    for (i, surface) in [(1, "floor"), (0, "wall")] {
        let warm = lit[i][0] - dark[i][0];
        assert!(dark[i][0] < 40., "{site} {surface}: dark {:?}", dark[i]);
        assert!(
            warm > 35. && warm > 1.45 * (lit[i][2] - dark[i][2]),
            "{site} {surface}: warm change {:?} => {:?}",
            dark[i],
            lit[i]
        );
        // Revisited texels see different jitter samples along a lighting
        // gradient. Compare radiance to the first lit capture within 5%.
        for c in 0..3 {
            let tolerance = 2.0f64.max(0.05 * (lit[i][c] - dark[i][c]).abs());
            assert!(
                (relit[i][c] - lit[i][c]).abs() <= tolerance,
                "{site} {surface}: relit {:?} vs {:?}",
                relit[i],
                lit[i]
            );
        }
        for (name, actual, expected) in [
            ("blocked", blocked[i], dark[i]),
            ("out of range", distant[i], dark[i]),
            ("disabled", off[i], dark[i]),
        ] {
            for c in 0..3 {
                assert!(
                    (actual[c] - expected[c]).abs() < 4.,
                    "{site} {surface} {name} channel {c}: {actual:?} vs {expected:?}"
                );
            }
        }
    }
    // With the lamp mirrored, both central receivers fall in shadow while
    // this other patch comes within range and sees the unobstructed light.
    assert!(
        blocked[2][0] - dark[2][0] > 25.,
        "{site}: adjacent lit patch {:?}",
        blocked[2]
    );
    assert!(
        (0..3).all(|c| (lit[2][c] - dark[2][c]).abs() < 4.),
        "{site} outside lamp radius: {:?} => {:?}",
        dark[2],
        lit[2]
    );
    Ok(())
}

#[test]
#[ignore = "requires Vulkan and the shared GPU measurement slot"]
fn authored_warm_light_obeys_range_and_occlusion_from_a_stationary_camera() -> Result<()> {
    let cache = std::env::temp_dir().join(format!("longvoxel-local-lights-{}", std::process::id()));
    std::fs::create_dir_all(&cache)?;
    let mut gpu = Gpu::new(false)?;
    check_site(&mut gpu, 32, 32, "origin", &cache)?;
    check_site(&mut gpu, -2_000_000, 3_000_000, "signed", &cache)?;
    std::fs::remove_dir_all(cache)?;
    Ok(())
}
