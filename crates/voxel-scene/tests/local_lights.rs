//! Vulkan acceptance for authored point lights and cached sun visibility.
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

fn frame(x: i64, z: i64) -> FrameSetup {
    FrameSetup {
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
    }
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
    let setup = frame(x, z);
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
    // Fill the wrapped cell with distant lights. The same warm light
    // must survive both the short list (including its second word) and
    // the complete tree when the list cannot represent all candidates.
    let mut comparisons = Vec::new();
    for n in [12, 28] {
        let extra = (0..24)
            .map(|i| voxel_engine::local_light::PointLight {
                position: [(x - 128 + 5) as f64, 4., (z + if i < n { 2 } else { 32 }) as f64],
                radius_m: 8.,
                color: [0., 1., 0.],
                intensity: 55.,
            })
            .collect::<Vec<_>>();
        scene.set_generated_lights(&extra)?;
        scene.apply(switch(false))?;
        let visible = capture(&scene, &format!("neighbours-{n}"))?;
        scene.set(rig, &pose(-4))?;
        let hidden = capture(&scene, &format!("moved-{n}"))?;
        comparisons.push((visible, hidden));
        scene.apply(switch(true))?;
        scene.set(rig, &pose(0))?;
        scene.set_generated_lights(&[])?;
        capture(&scene, &format!("clear-{n}"))?;
    }
    renderer.destroy(gpu);
    world.destroy(gpu);
    for (visible, hidden) in comparisons {
        for (a, b) in [(lit, visible), (blocked, hidden)] {
            for (x, y) in a.iter().flatten().zip(b.iter().flatten()) {
                assert!((x - y).abs() < 5., "{site} light lists {a:?} vs {b:?}");
            }
        }
    }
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

// The old table reduced (x, y, z, face, level, generation) to a single
// 32-bit hash before computing both bucket and fingerprint. In generation
// zero each upward-facing (x + 13, 192, -32) aliased (x, 192, -110).
// Visit the shaded strip first. Even the converged value for that row
// must not apply to the parallel sunlit one after a camera cut.
#[test]
#[ignore = "requires Vulkan and the shared GPU measurement slot"]
fn parallel_rows_keep_independent_sun_visibility() -> Result<()> {
    let scene = room(0, 0)?;
    // In generation zero these five y+ faces all land in bucket
    // 4093471. After the fourth, the fifth still needs its own value.
    let receivers = [
        (-462, -200),
        (-360, -299),
        (-127, -40),
        (219, 247),
        (266, 82),
    ];
    scene.voxels()?.edit(|edits| {
        for (x, z) in receivers {
            edits.fill(
                Shape::Box {
                    lo: [x - 19, 192, z - 19],
                    hi: [x + 19, 192, z + 19],
                },
                1,
            );
        }
        // A one-voxel floor over the room and a screen to its east.
        edits.fill(
            Shape::Box {
                lo: [32, 192, -134],
                hi: [112, 192, -8],
            },
            1,
        );
        edits.fill(
            Shape::Box {
                lo: [96, 193, -55],
                hi: [96, 230, -9],
            },
            1,
        );
    });
    let cache = std::env::temp_dir().join(format!("longvoxel-light-keys-{}", std::process::id()));
    std::fs::create_dir_all(&cache)?;
    let built = scene.build_voxels(&OpenOptions {
        cache_dir: cache.clone(),
        gen_angle: 0.001,
        quick: None,
    })?;
    let mut gpu = Gpu::new(false)?;
    let world = GpuWorld::new(&mut gpu, &built.world, 64, 256)?;
    let mut renderer = HeadlessRenderer::new(&mut gpu, WIDTH, HEIGHT)?;
    renderer
        .inner
        .bind_world(&gpu, &world.nodes, &world.mats, &world.normals, built.info);
    renderer.inner.set_materials(&mut gpu, scene.materials())?;
    let mut env = scene.env();
    env.sun_dir = glam::Vec3::new(1., 1., 0.).normalize();
    renderer.inner.set_environment(env);
    let mut measure = |x: f64, z: f64, frames: usize| -> Result<_> {
        let mut setup = frame(0, 0);
        setup.debug = 6.;
        setup.camera.pitch = -std::f32::consts::FRAC_PI_2;
        setup.camera.pos = DVec3::new(x + 0.5, 209., z + 0.5) / 16.;
        renderer.inner.discard_camera_history();
        for _ in 0..frames {
            renderer.render(&mut gpu, &setup)?;
        }
        let rgba = renderer.read_pixels(&gpu)?;
        if let Some(path) = std::env::var_os("LV_LOCAL_LIGHT_IMAGES") {
            let path = Path::new(&path);
            std::fs::create_dir_all(path)?;
            save_png(&path.join(format!("row-{x}.png")), WIDTH, HEIGHT, &rgba)?;
        }
        // At 1 m a voxel spans 13 pixels. Sample inside this voxel and
        // on either side, across rows, as controls.
        Ok([-13, 0, 13]
            .map(|offset| patch(&rgba, (WIDTH as i32 / 2 + offset) as u32, HEIGHT / 2)[0]))
    };
    let shadow = measure(77., -32., 64)?;
    let sun = measure(64., -110., 64)?;
    // Keep all five entries hot. The last view cannot succeed by
    // waiting for the first slot to expire.
    let mut crowded = Vec::new();
    for (x, z) in receivers {
        crowded.push(measure(x as f64, z as f64, 5)?);
    }
    renderer.destroy(&mut gpu);
    world.destroy(&mut gpu);
    std::fs::remove_dir_all(cache)?;
    eprintln!("sun visibility in shade {shadow:?}, outside {sun:?}");
    assert!(shadow.iter().all(|&v| v < 8.), "shadow {shadow:?}");
    assert!(sun.iter().all(|&v| v > 247.), "sun {sun:?}");
    assert!(
        crowded.iter().flatten().all(|&v| v > 247.),
        "lost light in a busy bucket {crowded:?}"
    );
    Ok(())
}

// A moving light invalidates the old samples every frame. Over the
// normal lifetime of one cache entry the visible texels of this floor
// fill several tables, even in the small test viewport.
#[test]
#[ignore = "requires Vulkan and the shared GPU measurement slot"]
fn continuous_sun_changes_cannot_exhaust_the_shadow_cache() -> Result<()> {
    let scene = room(0, 0)?;
    scene.voxels()?.edit(|edits| {
        // Uniform floor. The screen keeps the central test rectangle
        // in shadow throughout the turn, including the sudden changes.
        edits.fill(
            Shape::Box {
                lo: [-224, 192, -192],
                hi: [255, 192, 191],
            },
            1,
        );
        edits.fill(
            Shape::Box {
                lo: [216, 193, -220],
                hi: [216, 580, 220],
            },
            1,
        );
    });
    let cache = std::env::temp_dir().join(format!("longvoxel-sun-turn-{}", std::process::id()));
    std::fs::create_dir_all(&cache)?;
    let built = scene.build_voxels(&OpenOptions {
        cache_dir: cache.clone(),
        gen_angle: 0.001,
        quick: None,
    })?;
    let mut gpu = Gpu::new(false)?;
    let world = GpuWorld::new(&mut gpu, &built.world, 64, 256)?;
    let mut renderer = HeadlessRenderer::new(&mut gpu, WIDTH, HEIGHT)?;
    renderer
        .inner
        .bind_world(&gpu, &world.nodes, &world.mats, &world.normals, built.info);
    renderer.inner.set_materials(&mut gpu, scene.materials())?;
    let mut env = scene.env();
    let mut setup = frame(0, 0);
    setup.debug = 6.;
    setup.camera.pitch = -std::f32::consts::FRAC_PI_2;
    setup.camera.pos = DVec3::new(0., 383., 0.) / 16.;
    let mut results = Vec::new();
    for i in 0..721 {
        let offset = if i < 360 {
            if i % 2 == 0 {
                -0.13
            } else {
                0.13
            }
        } else {
            0.13 * (i as f32 * 0.01).sin()
        };
        env.sun_dir = glam::Vec3::new(1., 1., offset).normalize();
        renderer.inner.set_environment(env);
        renderer.render(&mut gpu, &setup)?;
        if i > 0 && i % 90 == 0 {
            let image = renderer.read_pixels(&gpu)?;
            let mut total = 0.;
            for y in HEIGHT / 4..3 * HEIGHT / 4 {
                for x in WIDTH / 4..3 * WIDTH / 4 {
                    total += f64::from(image[4 * (y * WIDTH + x) as usize]);
                }
            }
            results.push(total * 4. / f64::from(HEIGHT * WIDTH));
        }
    }
    // Sweep the shadow edge across the same pixels and back in small
    // steps. The camera stays still. A cache that just keeps the initial
    // samples would pass the occluded turn above.
    let mut sweep = Vec::new();
    renderer.inner.light_budget = 16_384;
    for i in 0..=400i32 {
        let x = 0.3 + (200 - i).unsigned_abs() as f32 * 0.0035;
        env.sun_dir = glam::Vec3::new(x, 1., env.sun_dir.z / env.sun_dir.y).normalize();
        renderer.inner.set_environment(env);
        renderer.render(&mut gpu, &setup)?;
        if matches!(i, 0 | 185 | 200 | 385 | 400) {
            sweep.push(patch(&renderer.read_pixels(&gpu)?, WIDTH / 2, HEIGHT / 2)[0]);
        }
    }
    // A large jump must also update the same faces after a camera cut.
    renderer.inner.discard_camera_history();
    env.sun_dir = glam::Vec3::new(-1., 1., 0.).normalize();
    renderer.inner.set_environment(env);
    for _ in 0..64 {
        renderer.render(&mut gpu, &setup)?;
    }
    let exposed = patch(&renderer.read_pixels(&gpu)?, WIDTH / 2, HEIGHT / 2);
    renderer.destroy(&mut gpu);
    world.destroy(&mut gpu);
    std::fs::remove_dir_all(cache)?;
    eprintln!(
        "sun visibility during turn {results:?}, sweep {sweep:?}, opposite direction {exposed:?}"
    );
    assert!(
        results.iter().all(|&v| v < 8.),
        "lost a shadow during continuous sun motion: {results:?}"
    );
    assert!(
        sweep[0] < 8. && sweep[1] > 240. && sweep[2] > 240. && sweep[3] < 15. && sweep[4] < 15.,
        "shadow failed to follow the moving sun at a reduced light budget: {sweep:?}"
    );
    assert!(
        exposed[0] > 247.,
        "stale shadow after turning around: {exposed:?}"
    );
    Ok(())
}

// Exercise a moving light when the camera is still, and a change
// remembered only by cached surfaces outside the current view.
#[test]
#[ignore = "requires Vulkan and the shared GPU measurement slot"]
fn carried_lamp_replaces_radiance_in_view_and_on_return() -> Result<()> {
    let (x, z) = (2_000_000, -2_000_000);
    let mut scene = room(x, z)?;
    scene.apply(Change::SetOff {
        target: Target::Entity(IdText("lamp".into())),
        off: false,
    })?;
    let cache = std::env::temp_dir().join(format!("longvoxel-carried-lamp-{}", std::process::id()));
    std::fs::create_dir_all(&cache)?;
    let built = scene.build_voxels(&OpenOptions {
        cache_dir: cache.clone(),
        gen_angle: 0.001,
        quick: None,
    })?;
    let mut gpu = Gpu::new(false)?;
    let world = GpuWorld::new(&mut gpu, &built.world, 64, 256)?;
    let mut view = HeadlessRenderer::new(&mut gpu, WIDTH, HEIGHT)?;
    view.inner
        .bind_world(&gpu, &world.nodes, &world.mats, &world.normals, built.info);
    view.inner.set_materials(&mut gpu, scene.materials())?;
    let mut env = scene.env();
    env.sun_intensity = 0.;
    env.haze = 0.;
    view.inner.set_environment(env);
    let setup = frame(x, z);
    let mut behind = setup;
    behind.camera.yaw = std::f32::consts::PI;
    let warm = scene.local_lights().1[0];
    let cool = voxel_engine::local_light::PointLight {
        color: [0.025, 0.2, 1.],
        ..warm
    };
    let mut sample = |lamp, frames, cut, camera: &FrameSetup| -> Result<_> {
        if cut {
            view.inner.discard_camera_history();
        }
        view.inner.set_local_lights(&mut gpu, &[lamp])?;
        for _ in 0..frames {
            view.render(&mut gpu, camera)?;
        }
        Ok(patch(&view.read_pixels(&gpu)?, WIDTH / 2, HEIGHT / 2))
    };
    let awake = sample(warm, 96, false, &setup)?;
    let blue = sample(cool, 32, false, &setup)?;
    let mut far = cool;
    far.position[2] += 44.;
    let away = sample(far, 32, false, &setup)?;
    let back = sample(warm, 32, false, &setup)?;
    // Turn away. The older lamp location has left the retained sweep
    // when we see the same receiver again.
    sample(far, 139, true, &behind)?;
    far.position[2] += 4.;
    sample(far, 6, false, &behind)?;
    let returned = sample(far, 16, true, &setup)?;
    let warm_again = sample(warm, 64, true, &setup)?;

    // The visible lamps can all leave and a new set arrive while this
    // surface stays outside the view. Do that without a frame between
    // the empty list and its replacement. One frame after a camera cut
    // the receiver must already have lost the original lamp's colour.
    view.inner.discard_camera_history();
    view.render(&mut gpu, &behind)?;
    view.inner.set_local_lights(&mut gpu, &[])?;
    view.inner.set_local_lights(&mut gpu, &[far])?;
    view.inner.discard_camera_history();
    view.render(&mut gpu, &setup)?;
    let replaced = patch(&view.read_pixels(&gpu)?, WIDTH / 2, HEIGHT / 2);
    let mut relit = [0.; 3];
    for i in 0..90 {
        env.sun_dir = glam::Vec3::new(1., 1., i as f32 * 0.001).normalize();
        view.inner.set_environment(env);
        let mut moving = warm;
        moving.position[0] += 0.1 * (i as f64 / 5.).sin();
        view.inner.set_local_lights(&mut gpu, &[moving])?;
        view.render(&mut gpu, &setup)?;
        if i == 89 {
            relit = patch(&view.read_pixels(&gpu)?, WIDTH / 2, HEIGHT / 2);
        }
    }
    view.destroy(&mut gpu);
    world.destroy(&mut gpu);
    std::fs::remove_dir_all(cache)?;
    eprintln!("carried lamp {awake:?} to {blue:?}, out {away:?}, back {back:?}, revisit {returned:?}, both moving {relit:?}");
    assert!(awake[0] > awake[2] + 35.);
    assert!(blue[2] > blue[0] + 35.);
    assert!(away.iter().chain(&returned).all(|value| *value < 12.));
    assert!(warm_again[0] > warm_again[2] + 35.);
    assert!(replaced.iter().all(|value| *value < 12.), "retired lamp {replaced:?}");
    assert!((awake[0] - back[0]).abs() < 10.);
    assert!((awake[0] - relit[0]).abs() < 20.);
    Ok(())
}

// The lamp is below the floor. Editing a shadow caster there must not
// leave dark cache misses on the sunlit surface directly above.
#[test]
#[ignore = "requires Vulkan and the shared GPU measurement slot"]
fn nearby_edits_leave_no_dark_texels_on_a_sunlit_floor() -> Result<()> {
    const W: u32 = 1152;
    const H: u32 = 720;
    let mut scene = room(0, 0)?;
    scene.apply(Change::SetOff {
        target: Target::Entity(IdText("lamp".into())),
        off: false,
    })?;
    scene.voxels()?.edit(|edits| {
        edits.fill(
            Shape::Box {
                lo: [-448, 192, -448],
                hi: [448, 192, 448],
            },
            1,
        );
    });
    let cache = std::env::temp_dir().join(format!("longvoxel-light-evict-{}", std::process::id()));
    std::fs::create_dir_all(&cache)?;
    let built = scene.build_voxels(&OpenOptions {
        cache_dir: cache.clone(),
        gen_angle: 0.001,
        quick: None,
    })?;
    let mut gpu = Gpu::new(false)?;
    let world = GpuWorld::new(&mut gpu, &built.world, 64, 256)?;
    let mut view = HeadlessRenderer::new(&mut gpu, W, H)?;
    view.inner
        .bind_world(&gpu, &world.nodes, &world.mats, &world.normals, built.info);
    view.inner.set_materials(&mut gpu, scene.materials())?;
    view.inner
        .set_local_lights(&mut gpu, scene.local_lights().1)?;
    let mut env = scene.env();
    env.sun_dir = glam::Vec3::new(0.45, 1., 0.45).normalize();
    view.inner.set_environment(env);
    let mut setup = frame(0, 0);
    setup.debug = 6.;
    setup.camera.pitch = -0.92;
    setup.camera.pos = DVec3::new(-9., 17.5, 0.);
    setup.checkerboard = true;
    setup.quarter = true;
    let mut dark = vec![];
    for pass in 0..6 {
        if pass > 0 {
            view.note_changed_box([72, 60, 25], [84, 75, 37]);
        }
        for _ in 0..96 {
            view.render(&mut gpu, &setup)?;
        }
        let rgba = view.read_pixels(&gpu)?;
        dark.push(rgba.chunks_exact(4).filter(|p| p[0] < 100).count());
        if let Some(path) = std::env::var_os("LV_LOCAL_LIGHT_IMAGES") {
            let path = Path::new(&path);
            std::fs::create_dir_all(path)?;
            save_png(&path.join(format!("evict-{pass}.png")), W, H, &rgba)?;
        }
    }
    view.destroy(&mut gpu);
    world.destroy(&mut gpu);
    std::fs::remove_dir_all(cache)?;
    eprintln!("dark pixels on sunlit floor after each edit {dark:?}");
    assert!(dark.iter().all(|&n| n == 0));
    Ok(())
}

#[test]
#[ignore = "requires Vulkan and the shared GPU measurement slot"]
fn successive_edits_only_restart_samples_in_reach_of_the_affected_lamps() -> Result<()> {
    let (x, z) = (-1_709_233, 1_477_614);
    let mut scene = room(x, z)?;
    scene.apply(Change::SetOff {
        target: Target::Entity(IdText("lamp".into())),
        off: false,
    })?;
    let cache = std::env::temp_dir().join(format!("longvoxel-light-local-{}", std::process::id()));
    std::fs::create_dir_all(&cache)?;
    let built = scene.build_voxels(&OpenOptions {
        cache_dir: cache.clone(),
        gen_angle: 0.001,
        quick: None,
    })?;
    let mut gpu = Gpu::new(false)?;
    let world = GpuWorld::new(&mut gpu, &built.world, 64, 256)?;
    let mut view = HeadlessRenderer::new(&mut gpu, WIDTH, HEIGHT)?;
    view.inner
        .bind_world(&gpu, &world.nodes, &world.mats, &world.normals, built.info);
    view.inner.set_materials(&mut gpu, scene.materials())?;
    let lamp = scene.local_lights().1[0];
    let mut distant = lamp;
    distant.position[0] += 106.;
    view.inner.set_local_lights(&mut gpu, &[lamp, distant])?;
    let mut setup = frame(x, z);
    setup.debug = 5.; // number of lighting samples already gathered
    setup.checkerboard = true;
    let mut sample = |edit: Option<i64>, frames| -> Result<f64> {
        for _ in 0..frames {
            if let Some(dx) = edit {
                let p = [(x + dx + 4) * 16, 64, (z + 2) * 16];
                view.note_changed_box(p, p.map(|a| a + 1));
            }
            view.render(&gpu, &setup)?;
        }
        Ok(patch(&view.read_pixels(&gpu)?, WIDTH / 2, HEIGHT / 2)[0])
    };
    let ready = sample(None, 144)?;
    let far = sample(Some(106), 80)?;
    let near = sample(Some(0), 80)?;
    let back = sample(None, 160)?;
    view.destroy(&mut gpu);
    world.destroy(&mut gpu);
    std::fs::remove_dir_all(cache)?;
    eprintln!("sample count, scaled to 255: {ready:.1} -> {far:.1} -> {near:.1} -> {back:.1}");
    assert!(ready > 200. && far > 200. && near < 150. && back > 200.);
    Ok(())
}
