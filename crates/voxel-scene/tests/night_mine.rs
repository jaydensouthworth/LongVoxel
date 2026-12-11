//! Walk the authored mine and measure its lights in the normal renderer.
mod common;

use anyhow::{Context, Result};
use glam::DVec3;
use std::path::Path;
use voxel_engine::{
    gpu::Gpu,
    gpu_world::GpuWorld,
    headless::{save_png, HeadlessRenderer},
    local_light::PointLight,
    types::{Camera, FrameSetup},
};
use voxel_scene::{
    Change, IdText, OpenOptions, Overrides, Project, Registry, Scene, Start, Target,
};
use voxel_sim::character::Character;

fn mine() -> Result<Scene> {
    let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    Scene::read(
        &project.scene("night-mine"),
        &Registry::core(),
        &Overrides::default(),
    )
}

#[test]
fn the_rail_line_is_walkable_and_the_pump_bulkhead_stops_the_character() -> Result<()> {
    let scene = mine()?;
    assert_eq!(scene.local_lights().1.len(), 8);
    assert!(scene.materials().has_emission());
    assert_eq!(scene.env().sun_intensity, 0.);
    let (mut world, gravity) = scene.character_world()?;
    let mut miner = Character::from_eye(DVec3::from_array(scene.start().at));
    for _ in 0..1_800 {
        miner.step(&mut world, DVec3::X * 4., false, gravity, 1. / 250.)?;
    }
    assert!(miner.grounded);
    assert!(
        (miner.eye().x - (44. - miner.half_m.x)).abs() < 1e-6,
        "stopped at {:?}",
        miner.eye()
    );
    assert!((miner.eye().z - 32.).abs() < 1e-8);
    Ok(())
}

fn frame(view: Start) -> FrameSetup {
    FrameSetup {
        camera: Camera {
            pos: DVec3::from_array(view.at),
            yaw: view.yaw_deg.to_radians(),
            pitch: view.pitch_deg.to_radians(),
            fov_y: view.fov_deg.to_radians(),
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

fn open_gpu(width: u32, height: u32, scene: &Scene) -> Result<(Gpu, GpuWorld, HeadlessRenderer)> {
    let built = scene.build_voxels(&OpenOptions {
        cache_dir: std::env::temp_dir().join("longvoxel-night-mine-cache"),
        gen_angle: 0.001,
        quick: None,
    })?;
    for (name, site) in [
        ("limestone", [44.0625, 9.625, 32.]),
        ("shale", [42.5, 9.625, 31.]),
        ("iron", [28.5, 8.09375, 31.46875]),
        ("ore", [31.9375, 8.75, 28.1875]),
    ] {
        assert_eq!(
            common::material(&built, 0, site),
            scene.material(name),
            "{site:?}"
        );
    }
    let mut gpu = Gpu::new(false)?;
    let world = GpuWorld::new(&mut gpu, &built.world, 64, 256)?;
    let mut renderer = HeadlessRenderer::new(&mut gpu, width, height)?;
    renderer
        .inner
        .bind_world(&gpu, &world.nodes, &world.mats, &world.normals, built.info);
    renderer.inner.set_environment(scene.env());
    renderer.inner.set_materials(&mut gpu, scene.materials())?;
    Ok((gpu, world, renderer))
}

const W: u32 = 640;
const H: u32 = 400;

fn capture(
    gpu: &mut Gpu,
    renderer: &mut HeadlessRenderer,
    scene: &Scene,
    view: Start,
    name: &str,
) -> Result<Vec<u8>> {
    renderer
        .inner
        .set_local_lights(gpu, scene.local_lights().1)?;
    let setup = frame(view);
    for _ in 0..160 {
        renderer.render(gpu, &setup)?;
    }
    let image = renderer.read_pixels(gpu)?;
    if let Some(out) = std::env::var_os("LV_MINE_IMAGES") {
        let dir = Path::new(&out);
        std::fs::create_dir_all(dir)?;
        save_png(&dir.join(format!("{name}.png")), W, H, &image)?;
    }
    Ok(image)
}

fn patch(image: &[u8], cx: u32, cy: u32) -> [f64; 3] {
    let mut sum = [0.; 3];
    for y in cy - 3..=cy + 3 {
        for x in cx - 3..=cx + 3 {
            let i = 4 * ((y * W + x) as usize);
            for c in 0..3 {
                sum[c] += f64::from(image[i + c]) / 49.;
            }
        }
    }
    sum
}

fn switch(scene: &mut Scene, name: &str, off: bool) -> Result<Change> {
    scene.apply(Change::SetOff {
        target: Target::Entity(IdText(format!("lamp.{name}"))),
        off,
    })
}

#[test]
#[ignore = "requires Vulkan and the shared GPU measurement slot"]
fn the_pump_divider_blocks_the_moved_lamp_and_the_ore_emits_in_the_dark() -> Result<()> {
    let mut scene = mine()?;
    let (mut gpu, world, mut renderer) = open_gpu(W, H, &scene)?;
    let pump = scene.view("pump.view")?.context("pump view")?;
    // The centre ray hits limestone at (44, 9.625, 32). The second patch
    // sees shale floor at (40.5, 8, 30.5), on the lamp side of the divider.
    let receivers = |image: &[u8]| [patch(image, W / 2, H / 2), patch(image, 172, 361)];
    let lit = receivers(&capture(&mut gpu, &mut renderer, &scene, pump, "pump-lit")?);
    let id = scene.id("lamp.pump").context("pump lamp")?;
    let move_to = |z| voxel_scene::kinds::Transform {
        at: [41., 9.625, z],
        ..Default::default()
    };
    scene.set(id, &move_to(30.))?;
    let blocked = receivers(&capture(
        &mut gpu,
        &mut renderer,
        &scene,
        pump,
        "pump-blocked",
    )?);
    switch(&mut scene, "pump", true)?;
    let off = receivers(&capture(&mut gpu, &mut renderer, &scene, pump, "pump-off")?);
    eprintln!("pump limestone and shale RGB: lit {lit:?}, behind divider {blocked:?}, off {off:?}");
    assert!(lit[0][0] - off[0][0] > 100. && lit[0][0] - lit[0][2] > 25.);
    assert!(blocked[0][0] < lit[0][0] * 0.2 && blocked[0][0] < off[0][0] + 5.);
    assert!(blocked[1][0] > lit[1][0] + 50. && blocked[1][0] > off[1][0] + 100.);
    scene.set(id, &move_to(34.))?;
    switch(&mut scene, "pump", false)?;
    let restored = receivers(&capture(
        &mut gpu,
        &mut renderer,
        &scene,
        pump,
        "pump-restored",
    )?);
    assert!((0..3).all(|i| (restored[0][i] - lit[0][i]).abs() < 5.));

    let entry = *scene.start();
    capture(&mut gpu, &mut renderer, &scene, entry, "gallery")?;
    for name in [
        "entrance", "timber", "crossing", "ore.low", "ore.high", "ore.deep", "pump", "access",
    ] {
        switch(&mut scene, name, true)?;
    }
    assert!(scene.local_lights().1.is_empty());
    let emissive = capture(&mut gpu, &mut renderer, &scene, entry, "ore-emitting")?;
    scene.apply(Change::Set {
        target: Target::Def("material".into(), "ore".into()),
        kind: String::new(),
        field: "emission".into(),
        value: Some(voxel_scene::file::raw("0.0")?),
    })?;
    renderer.inner.set_materials(&mut gpu, scene.materials())?;
    let dark = capture(&mut gpu, &mut renderer, &scene, entry, "ore-dark")?;
    let changed = emissive
        .chunks_exact(4)
        .zip(dark.chunks_exact(4))
        .filter(|(a, b)| u16::from(a[2]) > u16::from(b[2]) + 50 && a[2] > a[0])
        .count();
    eprintln!(
        "removing ore emission with all point lights off darkened {changed} blue pixels by >50/255"
    );
    assert!(changed > 400);
    renderer.destroy(&mut gpu);
    world.destroy(&mut gpu);
    Ok(())
}

fn clustered(lamps: &[PointLight], per_lamp: usize) -> Vec<PointLight> {
    let mut result = Vec::new();
    for source in lamps {
        for i in 0..per_lamp {
            let mut lamp = *source;
            // Distribute the same energy over a small visible cluster at the fixture.
            lamp.intensity /= per_lamp as f32;
            if per_lamp > 1 {
                let angle = std::f64::consts::TAU * i as f64 / per_lamp as f64;
                lamp.position[0] += 0.15 * angle.cos();
                lamp.position[2] += 0.15 * angle.sin();
            }
            result.push(lamp);
        }
    }
    result
}

#[test]
#[ignore = "native 1440p GPU timestamps on the shared measurement slot"]
fn gallery_light_scaling_on_a_moving_camera() -> Result<()> {
    let scene = mine()?;
    let (mut gpu, world, mut renderer) = open_gpu(2560, 1440, &scene)?;
    for per_lamp in [0, 1, 4, 16, 16, 4, 1, 0] {
        let lights = clustered(scene.local_lights().1, per_lamp);
        renderer.inner.set_local_lights(&mut gpu, &lights)?;
        let mut setup = frame(*scene.start());
        setup.checkerboard = true;
        setup.quarter = true;
        let mut total = Vec::new();
        let mut light = Vec::new();
        for tick in 0..560 {
            // Warm up at the entrance, then walk the same 16 m of track at 250 Hz.
            let p = f64::from((tick - 160i32).max(0)) / 399.;
            setup.camera.pos.x = scene.start().at[0] + 16. * p;
            setup.time_s = f64::from(tick) / 250.;
            let passes = renderer.render(&gpu, &setup)?;
            if tick >= 160 {
                total.push(passes.total());
                light.push(passes.light);
            }
        }
        total.sort_by(f64::total_cmp);
        light.sort_by(f64::total_cmp);
        let n = total.len();
        eprintln!(
            "{} lamps | {n} frames | GPU p50 {:.3} p99 {:.3} ms | light p50 {:.3} p99 {:.3} ms",
            lights.len(),
            total[n / 2],
            total[n * 99 / 100],
            light[n / 2],
            light[n * 99 / 100]
        );
    }
    renderer.destroy(&mut gpu);
    world.destroy(&mut gpu);
    Ok(())
}

#[test]
#[ignore = "native 1440p light edits and synchronized frames on the shared GPU slot"]
fn gallery_frame_with_one_edit_among_100k_lights() -> Result<()> {
    use std::time::Instant;
    let scene = mine()?;
    let (mut gpu, world, mut renderer) = open_gpu(2560, 1440, &scene)?;
    let mut lights = scene.local_lights().1.to_vec();
    let editing = lights[0];
    // The grid covers 2.4 km x 2.4 km x 240 m with finite local influence.
    for i in 0..(100_000 - lights.len()) {
        lights.push(PointLight {
            position: [
                32. + ((i % 100) as f64 - 50.) * 24.,
                9. + ((i / 10000) as f64 - 5.) * 24.,
                32. + ((i / 100 % 100) as f64 - 50.) * 24.,
            ],
            color: [1., 0.75, 0.5],
            radius_m: 7.,
            intensity: 3.,
        });
    }
    renderer.inner.set_local_lights(&mut gpu, &lights)?;
    for edit in [false, true, true, false] {
        let mut setup = frame(*scene.start());
        setup.checkerboard = true;
        setup.quarter = true;
        let mut samples = [(); 4].map(|_| Vec::new());
        for tick in 0..720usize {
            let p = tick.saturating_sub(120) as f64 / 599.;
            setup.camera.pos.x = scene.start().at[0] + 16. * p;
            setup.time_s = tick as f64 / 250.;
            let start = Instant::now();
            if edit {
                if tick % 2 == 0 {
                    lights.push(editing);
                } else {
                    lights.pop();
                }
                renderer.inner.set_local_lights(&mut gpu, &lights)?;
            }
            let updated = start.elapsed().as_secs_f64() * 1000.;
            let passes = renderer.render(&gpu, &setup)?;
            let wall = start.elapsed().as_secs_f64() * 1000.;
            if tick >= 120 {
                for (values, value) in
                    samples
                        .iter_mut()
                        .zip([updated, passes.light, passes.total(), wall])
                {
                    values.push(value);
                }
            }
        }
        for (phase, mut values) in [
            "set lights",
            "GPU lighting",
            "GPU frame",
            "synchronized frame",
        ]
        .into_iter()
        .zip(samples)
        {
            values.sort_by(f64::total_cmp);
            let n = values.len();
            eprintln!(
                "100k lights edit={edit} {phase} n={n} p50={:.3} p99={:.3} max={:.3} ms",
                values[n.div_ceil(2) - 1],
                values[n * 99 / 100],
                values[n - 1]
            );
        }
    }
    renderer.destroy(&mut gpu);
    world.destroy(&mut gpu);
    Ok(())
}
