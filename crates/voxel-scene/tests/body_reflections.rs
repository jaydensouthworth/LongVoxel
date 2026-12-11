//! A moving voxel body in water, using the normal headless frame graph.
use anyhow::Result;
use glam::{DVec3, Quat};
use voxel_engine::{
    bodies::BodyInstance,
    edit::Shape,
    gpu::Gpu,
    gpu_world::GpuWorld,
    headless::{save_png, HeadlessRenderer},
    types::{Camera, FrameSetup},
};
use voxel_scene::{Layer, OpenOptions, Overrides, Registry, Scene, Stack};

const DIMS: [u32; 3] = [8, 24, 24];

fn fill(s: &Scene, lo: [f64; 3], hi: [f64; 3], mat: u8) -> Result<()> {
    let grid = |p: [f64; 3]| [0, 1, 2].map(|i| ((p[i] + [32., 0., 32.][i]) * 16.) as i64);
    s.voxels()?.edit(|v| {
        v.fill(
            Shape::Box {
                lo: grid(lo),
                hi: grid(hi).map(|v| v - 1),
            },
            mat,
        )
    });
    Ok(())
}

fn room() -> Result<Scene> {
    let registry = Registry::core();
    let over = Overrides {
        anchor: Some([32., 3., 32.]),
        ..Default::default()
    };
    let layer = Layer::parse(
        std::path::Path::new("body-mirror.scene.ron"),
        r#"(
        format:1,name:"body-reflection-room",role:Scene,
        defs:{
            "world":{"main":(voxel_m:0.0625,depth:5,block:16)},
            "material":{
                "black":(id:1,look:Hard(albedo:(0.,0.,0.))),
                "red":(id:2,look:Hard(albedo:(1.,0.02,0.005)),emission:3.),
                "pool":(id:3,look:Clear(scatter:(0.,0.,0.),absorb:(8.,8.,8.),f0:0.95)),
            },
            "layer":{"base":(is:Generator(kind:"core:flat",with:(top_m:-10000.,surface:"black")))},
        },
        entities:[(id:"camera",parts:{"Transform":(at:(32.,3.,32.)),"Spawn":(),"View":()})],
    )"#,
    )?;
    let s = Scene::of(
        Stack::open_layer(layer, &registry, &over)?,
        &registry,
        &over,
    )?;
    for (lo, hi, mat) in [
        ([-1., 0., -5.], [10., 1., 5.], 1),
        ([9., 1., -5.], [10., 7., 5.], 1),
        ([-1., 7., -5.], [10., 8., 5.], 1),
        ([-1., 1., -6.], [10., 7., -5.], 1),
        ([-1., 1., 5.], [10., 7., 6.], 1),
        ([0., 1., -5.], [9., 2.5, 5.], 3),
    ] {
        fill(&s, lo, hi, mat)?;
    }
    Ok(s)
}

fn upload(s: &Scene, gpu: &mut Gpu, r: &mut HeadlessRenderer) -> Result<GpuWorld> {
    let built = s.build_voxels(&OpenOptions {
        cache_dir: std::env::temp_dir().join("longvoxel-body-reflection-room"),
        gen_angle: 0.001,
        quick: None,
    })?;
    let world = GpuWorld::new(gpu, &built.world, 64, 256)?;
    r.inner
        .bind_world(gpu, &world.nodes, &world.mats, &world.normals, built.info);
    r.inner.note_changed_box([496, 0, 416], [672, 128, 608]);
    Ok(world)
}

fn body(t: f32) -> BodyInstance {
    BodyInstance {
        pos: [6., 1.2, (t - 0.5) * 2.8],
        rot: Quat::from_rotation_x(0.7 * t).to_array(),
        com: [0.25, 0.75, 0.75],
        spare: [1., 0., 0.],
        ..Default::default()
    }
}

#[derive(Clone, Copy, Debug)]
struct Mask {
    count: u32,
    x: f64,
}

fn red(bytes: &[u8], width: u32, range: std::ops::Range<u32>) -> Mask {
    let (mut sum, mut count) = (0u64, 0);
    for y in range {
        for x in 0..width {
            let p = (4 * (y * width + x)) as usize;
            if bytes[p] > 105 && bytes[p] > bytes[p + 2].saturating_add(50) {
                sum += u64::from(x);
                count += 1;
            }
        }
    }
    Mask {
        count,
        x: sum as f64 / f64::from(count.max(1)),
    }
}

fn capture(
    gpu: &Gpu,
    r: &mut HeadlessRenderer,
    setup: &FrameSetup,
    tag: &str,
    bodies: Vec<BodyInstance>,
) -> Result<[Mask; 2]> {
    r.set_bodies(bodies);
    let mut times = Vec::new();
    for frame in 0..128 {
        let t = r.render(gpu, setup)?;
        if frame >= 48 {
            times.push((t.shade, t.total()));
        }
    }
    let [w, h] = [r.inner.width, r.inner.height];
    let pixels = r.read_pixels(gpu)?;
    if let Some(path) = std::env::var_os("LV_BODY_REFLECTION_IMAGES") {
        std::fs::create_dir_all(&path)?;
        save_png(
            &std::path::Path::new(&path).join(format!("{tag}.png")),
            w,
            h,
            &pixels,
        )?;
    }
    let masks = [red(&pixels, w, 0..h / 2 - 6), red(&pixels, w, h / 2 + 6..h)];
    let mut shade = times.iter().map(|v| v.0).collect::<Vec<_>>();
    let mut total = times.iter().map(|v| v.1).collect::<Vec<_>>();
    shade.sort_by(f64::total_cmp);
    total.sort_by(f64::total_cmp);
    eprintln!("{tag} direct/reflected {masks:?}, shade p50/p99 {:.3}/{:.3} ms, GPU p50/p99 {:.3}/{:.3} ms",
        shade[40], shade[79], total[40], total[79]);
    Ok(masks)
}

#[test]
#[ignore = "requires a Vulkan GPU"]
fn moving_voxel_body_is_reflected_only_across_visible_water() -> Result<()> {
    let scene = room()?;
    let mut gpu = Gpu::new(false)?;
    let [w, h] = if std::env::var_os("LV_BODY_REFLECTION_1440P").is_some() {
        [2560, 1440]
    } else {
        [640, 400]
    };
    let mut r = HeadlessRenderer::new(&mut gpu, w, h)?;
    let mut env = scene.env();
    env.sun_intensity = 0.;
    env.haze = 0.;
    r.inner.set_environment(env);
    let world = upload(&scene, &mut gpu, &mut r)?;
    r.inner.set_materials(&mut gpu, scene.materials())?;
    let mut voxels = vec![0; DIMS.iter().product::<u32>() as usize];
    for z in 0..DIMS[2] {
        for y in 0..DIMS[1] {
            if z >= 6 && y >= 6 {
                continue;
            }
            for x in 0..DIMS[0] {
                voxels[(x + DIMS[0] * (y + DIMS[1] * z)) as usize] = 2;
            }
        }
    }
    r.set_body_models(&[(DIMS, &voxels)])?;
    let setup = FrameSetup {
        camera: Camera {
            pos: DVec3::new(32., 3., 32.),
            yaw: 0.,
            pitch: 0.,
            fov_y: 60f32.to_radians(),
        },
        lod_bias: 1.,
        debug: 0.,
        beam: false,
        checkerboard: false,
        quarter: true,
        eighth: false,
        sixteenth: false,
        temporal_start: true,
        eye_submerged: false,
        clearance_vox: 0.,
        time_s: 0.,
    };
    let off = capture(&gpu, &mut r, &setup, "off", vec![])?;
    let left = capture(&gpu, &mut r, &setup, "left", vec![body(0.)])?;
    // The L leaves one quadrant empty. Its missing upper-right corner in
    // the direct view appears at the lower right of its reflected image.
    let rgba = r.read_pixels(&gpu)?;
    for (x, y, filled) in [
        (208., 102., true),
        (260., 102., false),
        (260., 160., true),
        (202., 360., true),
        (257., 360., false),
        (257., 289., true),
    ] {
        let x = (f64::from(w) / 2. + (x - 320.) * f64::from(h) / 400.) as usize;
        let y = (y * f64::from(h) / 400.) as usize;
        let k = 4 * (y * w as usize + x);
        assert_eq!(
            rgba[k] > 105 && rgba[k] > rgba[k + 2].saturating_add(50),
            filled,
            "voxel at ({x}, {y})"
        );
    }
    for i in 1..=48 {
        r.set_bodies(vec![body(i as f32 / 48.)]);
        r.render(&gpu, &setup)?;
    }
    let in_motion = red(&r.read_pixels(&gpu)?, w, h / 2 + 6..h);
    let mut resting = body(1.);
    resting.spare[0] = 0.;
    let right = capture(&gpu, &mut r, &setup, "right", vec![resting])?;
    r.set_bodies(vec![]);
    for _ in 0..4 {
        r.render(&gpu, &setup)?;
    }
    let gone = red(&r.read_pixels(&gpu)?, w, h / 2 + 6..h);
    eprintln!("moving reflection {in_motion:?}, four frames after removal {gone:?}");
    // The ray can reject a complete group outside its box. The same
    // reflected body must survive among instances on the far side of the eye.
    let mut crowd: Vec<_> = (1..128)
        .map(|i| BodyInstance {
            pos: [-80. - (i % 8) as f32, 2., (i / 8) as f32],
            slot: i as f32,
            ..body(1.)
        })
        .collect();
    crowd.push(body(1.));
    let crowded = capture(&gpu, &mut r, &setup, "crowd", crowd)?;
    let removed = capture(&gpu, &mut r, &setup, "removed", vec![])?;
    fill(&scene, [2.5, 2.5, -5.], [2.75, 3.875, 5.], 1)?;
    let shutter = upload(&scene, &mut gpu, &mut r)?;
    let blocked = capture(&gpu, &mut r, &setup, "shutter", vec![body(1.)])?;
    fill(&scene, [2.5, 2.5, -5.], [2.75, 3.875, 5.], 0)?;
    fill(&scene, [0., 1., -5.], [9., 2.5, 5.], 1)?;
    let floor = upload(&scene, &mut gpu, &mut r)?;
    let dry = capture(&gpu, &mut r, &setup, "dry", vec![body(1.)])?;
    r.destroy(&mut gpu);
    for w in [world, shutter, floor] {
        w.destroy(&mut gpu);
    }
    assert!(
        left[0].count > 250 && right[0].count > 250 && left[1].count > 150 && right[1].count > 150
    );
    let direct = right[0].x - left[0].x;
    let image = right[1].x - left[1].x;
    assert!(
        direct.abs() > 60. && (direct - image).abs() < 32. * h as f64 / 400.,
        "movement in pixels direct {direct}, reflected {image}"
    );
    assert!(
        (in_motion.x - right[1].x).abs() < h as f64 * 0.07 && in_motion.count > 100,
        "moving {in_motion:?} settled {right:?}"
    );
    assert!(
        gone.count < right[1].count / 10,
        "after one full quarter-rate cycle {gone:?}, was {right:?}"
    );
    assert!(
        (crowded[1].x - right[1].x).abs() < 2.
            && crowded[1].count.abs_diff(right[1].count) < right[1].count / 10,
        "single {right:?}, crowded {crowded:?}"
    );
    for m in [off, removed] {
        assert!(m[0].count < 10 && m[1].count < 10, "{m:?}");
    }
    for m in [blocked, dry] {
        assert!(m[0].count > 180 && m[1].count < 15, "{m:?}");
    }
    Ok(())
}
