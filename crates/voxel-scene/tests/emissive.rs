//! Authored material emission on the everyday lit Vulkan path.
mod common;
use anyhow::Result;
use glam::DVec3;
use std::path::Path;
use voxel_engine::{
    edit::Shape,
    gpu::Gpu,
    gpu_world::GpuWorld,
    headless::{save_png, HeadlessRenderer},
    types::{Camera, FrameSetup},
};
use voxel_scene::{Change, Layer, OpenOptions, Overrides, Registry, Scene, Stack, Target};

const WIDTH: u32 = 384;
const HEIGHT: u32 = 240;

fn room() -> Result<Scene> {
    let registry = Registry::core();
    let over = Overrides {
        anchor: Some([32., 3., 32.]),
        ..Default::default()
    };
    let text = r#"(
        format:1,name:"panel-room",role:Scene,
        defs:{
            "world":{"main":(voxel_m:0.0625,depth:5,block:16)},
            "material":{
                "plaster":(id:1,look:Hard(albedo:(0.7,0.7,0.7))),
                "ceramic":(id:2,look:Hard(albedo:(1.0,0.12,0.01))),
                "pool":(id:3,look:Clear(scatter:(0.,0.,0.),absorb:(8.,8.,8.),f0:0.95)),
                "black":(id:4,look:Hard(albedo:(0.,0.,0.))),
            },
            "layer":{"base":(is:Generator(kind:"core:flat",with:(top_m:-10000.,surface:"plaster")))},
        },
        entities:[(id:"camera",parts:{"Transform":(at:(32.0,3.0,32.0)),"Spawn":(),"View":()})],
    )"#;
    let layer = Layer::parse(Path::new("panel-room.scene.ron"), text)?;
    let scene = Scene::of(
        Stack::open_layer(layer, &registry, &over)?,
        &registry,
        &over,
    )?;
    for (lo, hi, mat) in [
        ([-1., 0., -4.], [9., 1., 3.], 4),
        ([-1., 7., -4.], [9., 8., 3.], 4),
        ([-1., 1., -4.], [9., 7., -3.], 4),
        ([-1., 1., 2.5], [9., 7., 3.], 1),
        ([8., 1., -3.], [9., 7., 2.5], 4),
        // Flush with the black wall. The side receiver and real water image
        // both see the front face. Neither is itself an emitting material.
        ([8., 4., -1.], [8.25, 6., 1.], 2),
        ([0., 1., -3.], [8., 2.5, 2.5], 3),
    ] {
        fill(&scene, lo, hi, mat)?;
    }
    Ok(scene)
}

fn fill(scene: &Scene, lo: [f64; 3], hi: [f64; 3], mat: u8) -> Result<()> {
    let grid = |p: [f64; 3]| {
        [0, 1, 2]
            .map(|i| ([32., 0., 32.][i] + p[i]) * 16.)
            .map(|v| v as i64)
    };
    scene.voxels()?.edit(|layer| {
        layer.fill(
            Shape::Box {
                lo: grid(lo),
                hi: grid(hi).map(|v| v - 1),
            },
            mat,
        )
    });
    Ok(())
}

fn emission(value: &str) -> Result<Change> {
    Ok(Change::Set {
        target: Target::Def("material".into(), "ceramic".into()),
        kind: String::new(),
        field: "emission".into(),
        value: Some(voxel_scene::file::raw(value)?),
    })
}

#[test]
fn emission_is_finite_nonnegative_undoable_and_has_no_procedural_cache_cost() -> Result<()> {
    let mut scene = room()?;
    let key = scene.cache_key("near", 0.001);
    let initial = scene.materials().gpu_bytes().to_vec();
    assert!(!scene.materials().has_emission());
    let before = scene.materials_version();
    scene.drain();
    for bad in ["-0.1", "NaN", "inf", "-inf"] {
        let e = scene.apply(emission(bad)?).unwrap_err();
        assert!(
            format!("{e:#}").contains("emission must be finite and nonnegative"),
            "{bad}: {e:#}"
        );
        assert_eq!(scene.materials_version(), before);
        assert_eq!(scene.materials().gpu_bytes(), initial);
    }
    let undo = scene.apply(emission("2.0")?)?;
    assert_eq!(scene.drain(), vec![voxel_scene::Cost::Reupload]);
    assert!(scene.materials().has_emission());
    assert_ne!(scene.materials_version(), before);
    assert_eq!(scene.cache_key("near", 0.001), key);
    scene.apply(undo)?;
    assert_eq!(scene.materials().gpu_bytes(), initial);
    Ok(())
}

fn upload(scene: &Scene, gpu: &mut Gpu, r: &mut HeadlessRenderer) -> Result<GpuWorld> {
    let built = scene.build_voxels(&OpenOptions {
        cache_dir: std::env::temp_dir().join("longvoxel-emission-room-cache"),
        gen_angle: 0.001,
        quick: None,
    })?;
    for (at, id) in [([40.03, 5.03, 32.03], 2), ([38., 4., 34.53], 1)] {
        assert_eq!(
            common::material(&built, 0, at),
            Some(id),
            "packed world at {at:?}"
        );
    }
    let w = &built.world;
    let world = GpuWorld::new(
        gpu,
        w,
        w.nodes.len() as u32 + 1024,
        4 * w.materials_packed.len() as u32 + 65536,
    )?;
    r.inner
        .bind_world(gpu, &world.nodes, &world.mats, &world.normals, built.info);
    Ok(world)
}

// The shutter does not change the root or its bounds. Replacing
// descriptors here would also discard the whole cache, masking missed
// invalidations on a live edit.
fn refresh(scene: &Scene, gpu: &mut Gpu, world: &GpuWorld) -> Result<()> {
    let built = scene.build_voxels(&OpenOptions {
        cache_dir: std::env::temp_dir().join("longvoxel-emission-room-cache"),
        gen_angle: 0.001,
        quick: None,
    })?;
    let w = &built.world;
    for (buffer, bytes) in [
        (&world.nodes, bytemuck::cast_slice(&w.nodes)),
        (&world.mats, bytemuck::cast_slice(&w.materials_packed)),
        (&world.normals, bytemuck::cast_slice(&w.normals_packed)),
    ] {
        gpu.upload_to_buffer(buffer, 0, bytes)?;
    }
    Ok(())
}

fn mean(bytes: &[u8], x: u32, y: u32, r: u32) -> [f64; 3] {
    let mut sums = [0u32; 3];
    for v in y - r..=y + r {
        for u in x - r..=x + r {
            let at = 4 * (v * WIDTH + u) as usize;
            for c in 0..3 {
                sums[c] += u32::from(bytes[at + c]);
            }
        }
    }
    sums.map(|s| f64::from(s) / f64::from((2 * r + 1).pow(2)))
}

fn setup(lod_bias: f32) -> FrameSetup {
    FrameSetup {
        camera: Camera {
            pos: DVec3::new(32., 3., 32.),
            yaw: 0.,
            pitch: 0.,
            fov_y: 60f32.to_radians(),
        },
        lod_bias,
        debug: 0.,
        beam: false,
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

fn capture(gpu: &Gpu, r: &mut HeadlessRenderer, tag: &str, lod_bias: f32) -> Result<[[f64; 3]; 3]> {
    let setup = setup(lod_bias);
    let mut gpu_ms = Vec::new();
    for frame in 0..192 {
        let passes = r.render(gpu, &setup)?;
        if frame >= 64 {
            gpu_ms.push(passes.total());
        }
    }
    gpu_ms.sort_by(f64::total_cmp);
    let rgba = r.read_pixels(gpu)?;
    if let Some(p) = std::env::var_os("LV_EMISSION_IMAGES") {
        let p = Path::new(&p);
        std::fs::create_dir_all(p)?;
        save_png(&p.join(format!("{tag}.png")), WIDTH, HEIGHT, &rgba)?;
    }
    // The camera is level, with a 208 px focal length. These patches see
    // x=8,y=5,z=0, its image about the y=2.5 plane, and x=6,y=4,z=2.5.
    let probes = [
        mean(&rgba, 192, 68, 5),
        mean(&rgba, 192, 198, 5),
        mean(&rgba, 279, 85, 10),
    ];
    eprintln!(
        "{tag} panel {:?}, water {:?}, plaster {:?}, GPU p50 {:.3} ms p99 {:.3} ms",
        probes[0], probes[1], probes[2], gpu_ms[64], gpu_ms[126]
    );
    Ok(probes)
}

#[test]
#[ignore = "requires Vulkan and the shared GPU measurement slot"]
fn visible_reflected_and_incident_emission_respect_an_opaque_shutter() -> Result<()> {
    let mut scene = room()?;
    let mut gpu = Gpu::new(false)?;
    let mut r = HeadlessRenderer::new(&mut gpu, WIDTH, HEIGHT)?;
    let mut env = scene.env();
    env.sun_intensity = 0.;
    env.haze = 0.;
    r.inner.set_environment(env);
    let world = upload(&scene, &mut gpu, &mut r)?;
    r.inner.set_materials(&mut gpu, scene.materials())?;
    let dark = capture(&gpu, &mut r, "dark", 1.)?;
    let undo = scene.apply(emission("5.0")?)?;
    r.inner.set_materials(&mut gpu, scene.materials())?;
    let bright = capture(&gpu, &mut r, "bright", 1.)?;
    let coarse = capture(&gpu, &mut r, "coarse", 16.)?;
    scene.apply(undo)?;
    r.inner.set_materials(&mut gpu, scene.materials())?;
    let off = capture(&gpu, &mut r, "off", 1.)?;
    scene.apply(emission("3.0e38")?)?;
    r.inner.set_materials(&mut gpu, scene.materials())?;
    let hot = capture(&gpu, &mut r, "hdr", 1.)?;
    assert!(hot[0].iter().all(|&c| c > 245.), "HDR overflow: {hot:?}");
    scene.apply(emission("5.0")?)?;
    r.inner.set_materials(&mut gpu, scene.materials())?;
    // Refill the pool with matte black while the lamp and wall stay lit.
    fill(&scene, [0., 1., -3.], [8., 2.5, 2.5], 4)?;
    let dry_world = upload(&scene, &mut gpu, &mut r)?;
    r.inner.note_changed_box([512, 16, 464], [639, 39, 551]);
    let dry = capture(&gpu, &mut r, "dry", 1.)?;
    fill(&scene, [0., 1., -3.], [8., 2.5, 2.5], 3)?;
    // Cover the front with one black voxel of thickness. The emitting voxels
    // still exist inside the casing, and the palette stays bound.
    fill(&scene, [7.9375, 3.9375, -1.0625], [8., 6.0625, 1.0625], 4)?;
    refresh(&scene, &mut gpu, &dry_world)?;
    r.inner.note_changed_box([639, 63, 495], [640, 96, 528]);
    let blocked = capture(&gpu, &mut r, "shutter", 1.)?;
    // Open only one 6.25 cm voxel in the shutter.
    fill(&scene, [7.9375, 5., 0.], [8., 5.0625, 0.0625], 0)?;
    refresh(&scene, &mut gpu, &dry_world)?;
    r.inner.note_changed_box([639, 80, 512], [639, 80, 512]);
    let tiny = capture(&gpu, &mut r, "pinhole", 1.)?;
    r.destroy(&mut gpu);
    for w in [world, dry_world] {
        w.destroy(&mut gpu);
    }
    for (i, surface) in ["panel", "water", "wall"].iter().enumerate() {
        assert!(
            bright[i][0] - dark[i][0] > 32. && bright[i][0] - bright[i][2] > 25.,
            "{surface}: {:?} -> {:?}",
            dark[i],
            bright[i]
        );
        assert!(
            (0..3)
                .all(|c| (off[i][c] - dark[i][c]).abs() < 3.
                    && (blocked[i][c] - dark[i][c]).abs() < 3.),
            "{surface} off/shutter"
        );
    }
    assert!(
        coarse[0][0] > 180. && coarse[1][0] > 150.,
        "coarse panel / water: {coarse:?}"
    );
    assert!(
        dry[0][0] > 120. && dry[2][0] > 32. && dry[1][0] < 5.,
        "dry control: {dry:?}"
    );
    assert!(
        tiny[0][0] > 1. && tiny[0][0] < bright[0][0] / 4.,
        "direct pinhole {tiny:?}"
    );
    assert!(
        tiny[2][0] < bright[2][0] * 0.15,
        "pinhole receiver {tiny:?}"
    );
    Ok(())
}

#[test]
#[ignore = "requires Vulkan and the shared GPU measurement slot"]
fn stationary_palette_changes_reach_every_pixel_in_one_quarter_rate_cycle() -> Result<()> {
    let mut scene = room()?;
    let mut gpu = Gpu::new(false)?;
    let mut r = HeadlessRenderer::new(&mut gpu, WIDTH, HEIGHT)?;
    let mut env = scene.env();
    env.sun_intensity = 0.;
    env.haze = 0.;
    r.inner.set_environment(env);
    let world = upload(&scene, &mut gpu, &mut r)?;
    let mut view = setup(1.);
    view.checkerboard = true;
    view.quarter = true;
    let mut panels = Vec::new();
    for value in ["0.0", "5.0", "0.0"] {
        scene.apply(emission(value)?)?;
        r.inner.set_materials(&mut gpu, scene.materials())?;
        for frame in 1..=192 {
            r.render(&gpu, &view)?;
            if matches!(frame, 4 | 8 | 16 | 32 | 64 | 192) {
                let rgba = r.read_pixels(&gpu)?;
                let panel = mean(&rgba, 192, 68, 5)[0];
                let wall = mean(&rgba, 279, 85, 10)[0];
                panels.push(panel);
                eprintln!("emission {value} frame {frame}: direct {panel:.1} reflected {wall:.1}");
            }
        }
    }
    r.destroy(&mut gpu);
    world.destroy(&mut gpu);
    let dark = panels[5];
    let bright = panels[11];
    assert!(bright - dark > 50.);
    // Indirect light accumulates over many samples, but direct emission
    // must update at each pixel's first visit with the new palette.
    for (i, target) in [(6, bright), (12, dark)] {
        assert!(
            (panels[i] - target).abs() < 0.02 * (bright - dark),
            "{panels:?}"
        );
    }
    Ok(())
}
