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
                "pane":(id:5,look:Clear(scatter:(0.,0.,0.),absorb:(0.,0.,0.),f0:0.05),matter:Solid()),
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

// A lamp in front of the camera is seen through the glass. A second,
// behind the camera, can only be seen in its reflection.
#[test]
#[ignore = "requires Vulkan and the shared GPU measurement slot"]
fn upright_glass_preserves_sight_lines_and_reflects_the_room() -> Result<()> {
    let mut scene = room()?;
    scene.apply(emission("4.0")?)?;
    fill(&scene, [-0.5, 2.75, -1.], [-0.25, 3.5, 1.], 2)?;
    let mut gpu = Gpu::new(false)?;
    let mut r = HeadlessRenderer::new(&mut gpu, WIDTH, HEIGHT)?;
    let mut env = scene.env();
    env.sun_intensity = 0.;
    env.haze = 0.;
    r.inner.set_environment(env);
    r.inner.set_materials(&mut gpu, scene.materials())?;
    let mut shots = Vec::new();
    for (tag, quarter, material) in [
        ("without", false, 0),
        ("glass", false, 5),
        ("quarter", true, 5),
        ("screen", false, 4),
    ] {
        fill(&scene, [3., 2.5, -2.], [3.125, 6., 2.], material)?;
        let world = upload(&scene, &mut gpu, &mut r)?;
        let mut view = setup(1.);
        view.checkerboard = quarter;
        view.quarter = quarter;
        for _ in 0..80 {
            r.render(&gpu, &view)?;
        }
        let rgba = r.read_pixels(&gpu)?;
        if let Some(dir) = std::env::var_os("LV_EMISSION_IMAGES") {
            std::fs::create_dir_all(&dir)?;
            save_png(
                &Path::new(&dir).join(format!("pane-{tag}.png")),
                WIDTH,
                HEIGHT,
                &rgba,
            )?;
        }
        // Lower edge of the far panel projects to row 94. A ray bent
        // once as for deep water would miss this panel at row 90.
        let direct = mean(&rgba, 192, 90, 1);
        let reflected = mean(&rgba, 192, 114, 3);
        eprintln!("{tag} through {direct:?} reflected {reflected:?}");
        shots.push((direct, reflected));
        world.destroy(&mut gpu);
    }
    r.destroy(&mut gpu);
    assert!(shots[0].0[0] > shots[3].0[0] + 80.);
    for &(direct, reflected) in &shots[1..3] {
        assert!(direct[0] > shots[0].0[0] - 25. && direct[0] > direct[2] + 35.);
        assert!(reflected[0] > shots[0].1[0] + 28. && reflected[0] > reflected[2] + 30.);
    }
    Ok(())
}

/// What is seen through a pane is followed from frame to frame at its
/// own distance, not at the pane's. The eye walks sideways past a
/// window a few paces off, with a bright panel on the far wall behind
/// it: at the end of the walk the panel's upright edges are where a
/// still picture from the same place has them, as nearly as they are
/// with no glass in the window at all.
///
/// (They were followed at the pane's distance. In a game, a street seen
/// through a leaded window from a pace away slid twenty pixels a frame
/// against its own history as the player walked past, and stood as a
/// stippled smear for as long as they moved.)
#[test]
fn what_is_seen_through_a_pane_does_not_smear_as_the_eye_moves() -> Result<()> {
    let mut scene = room()?;
    scene.apply(emission("4.0")?)?;
    let mut gpu = Gpu::new(false)?;
    let mut r = HeadlessRenderer::new(&mut gpu, WIDTH, HEIGHT)?;
    let mut env = scene.env();
    env.sun_intensity = 0.;
    env.haze = 0.;
    r.inner.set_environment(env);
    r.inner.set_materials(&mut gpu, scene.materials())?;
    let mut smear = Vec::new();
    for (tag, material) in [("open", 0), ("glass", 5)] {
        fill(&scene, [3., 2.5, -2.], [3.125, 6., 2.], material)?;
        let world = upload(&scene, &mut gpu, &mut r)?;
        // At rest, where the walk is to end.
        let mut view = setup(1.);
        for _ in 0..80 {
            r.render(&gpu, &view)?;
        }
        let still = r.read_pixels(&gpu)?;
        // Past the window: sideways, a centimetre and a half a frame.
        let frames = 48;
        for i in 0..=frames {
            view.camera.pos.z = 32. - 0.015 * f64::from(frames - i);
            view.time_s = f64::from(i) / 200.;
            r.render(&gpu, &view)?;
        }
        let moving = r.read_pixels(&gpu)?;
        if let Some(dir) = std::env::var_os("LV_EMISSION_IMAGES") {
            std::fs::create_dir_all(&dir)?;
            save_png(&Path::new(&dir).join(format!("walk-{tag}-still.png")), WIDTH, HEIGHT, &still)?;
            save_png(&Path::new(&dir).join(format!("walk-{tag}-moving.png")), WIDTH, HEIGHT, &moving)?;
        }
        // About the panel's two upright edges (it spans columns 166 to
        // 218 and rows 42 to 94).
        let (mut sum, mut count) = (0f64, 0f64);
        for y in 50..86 {
            for x in (156..176).chain(208..228) {
                let at = 4 * (y * WIDTH + x) as usize;
                for c in 0..3 {
                    sum += (f64::from(still[at + c]) - f64::from(moving[at + c])).abs();
                    count += 1.;
                }
            }
        }
        eprintln!("{tag}: the moving picture is {:.2} of 255 from the still one about the panel's edges", sum / count);
        smear.push(sum / count);
        world.destroy(&mut gpu);
    }
    r.destroy(&mut gpu);
    assert!(
        smear[1] < 1.6 * smear[0] + 2.5,
        "through glass the edges are {:.2} off, {:.2} with none",
        smear[1],
        smear[0]
    );
    Ok(())
}

#[test]
fn a_profile_is_a_finite_opaque_material_edit_at_every_world_resolution() -> Result<()> {
    use voxel_engine::material::Pattern;
    use voxel_scene::{
        kinds::{Finish, Relief},
        Cost,
    };
    let mut scene = room()?;
    let original = scene.material_definition("plaster")?;
    let mut def = original.clone();
    let key = scene.cache_key("near", 0.001);
    let bytes = scene.materials().gpu_bytes().to_vec();
    def.relief = Some(Relief {
        pattern: Pattern::RunningBond,
        size_m: [0.61, 0.27],
        strength: 0.8,
    });
    assert!(scene.material_change("plaster", &def).is_err());
    def.finish = Some(Finish {
        roughness: 0.77,
        f0: 0.04,
    });
    for (width, height, strength) in [
        (0., 1., 0.5),
        (0.1, f32::NAN, 0.5),
        (0.2, -0.1, 0.5),
        (1., 2., 1.1),
        (0.3, 0.2, f32::NAN),
    ] {
        let mut bad = def.clone();
        bad.relief = Some(Relief {
            pattern: Pattern::Boards,
            size_m: [width, height],
            strength,
        });
        assert!(scene.material_change("plaster", &bad).is_err());
    }
    let (set, cost) = scene.material_change("plaster", &def)?;
    assert_eq!(cost, Cost::Reupload);
    let undo = scene.apply(set)?;
    let brick = scene.materials().gpu_bytes().to_vec();
    assert_eq!(brick.len(), bytes.len());
    assert_eq!(scene.material_definition("plaster")?, def);
    assert_eq!(scene.cache_key("near", 0.001), key);
    def.relief.as_mut().unwrap().pattern = Pattern::Boards;
    let (wood, cost) = scene.material_change("plaster", &def)?;
    assert_eq!(cost, Cost::Reupload);
    scene.drain();
    let restore = scene.apply(wood)?;
    assert_eq!(scene.drain(), vec![Cost::Reupload]);
    assert_ne!(scene.materials().gpu_bytes(), brick);
    assert_eq!(scene.cache_key("near", 0.001), key);
    scene.apply(restore)?;
    assert_eq!(scene.materials().gpu_bytes(), brick);
    scene.apply(undo)?;
    assert_eq!(scene.materials().gpu_bytes(), bytes);
    assert_eq!(scene.material_definition("plaster")?, original);
    Ok(())
}

#[test]
fn leads_require_a_solid_pane_and_leave_the_underlying_glass_intact() -> Result<()> {
    use voxel_engine::material::Pattern;
    use voxel_scene::{kinds::Relief, Cost};

    let mut scene = room()?;
    let key = scene.cache_key("near", 0.001);
    let lattice = Relief {
        pattern: Pattern::Lattice,
        size_m: [0.21, 0.3],
        strength: 0.9,
    };
    for name in ["pool", "plaster"] {
        let mut def = scene.material_definition(name)?;
        def.relief = Some(lattice);
        assert!(scene.material_change(name, &def).is_err());
    }
    let mut pane = scene.material_definition("pane")?;
    let initial = scene.materials().gpu_bytes().to_vec();
    pane.relief = Some(lattice);
    let (change, cost) = scene.material_change("pane", &pane)?;
    assert_eq!(cost, Cost::Reupload);
    let undo = scene.apply(change)?;
    assert_eq!(scene.material_definition("pane")?, pane);
    assert_eq!(scene.cache_key("near", 0.001), key);
    assert_ne!(scene.materials().gpu_bytes(), initial);
    scene.apply(undo)?;
    assert_eq!(scene.materials().gpu_bytes(), initial);
    Ok(())
}

#[test]
#[ignore = "requires Vulkan and the shared GPU measurement slot"]
fn thin_leads_and_stone_joints_survive_a_sparse_resolve() -> Result<()> {
    use voxel_engine::material::Pattern;
    use voxel_scene::kinds::{Finish, Relief};
    let mut scene = room()?;
    scene.apply(emission("3.0")?)?;
    // The middle of the red panel is behind glass. Its right neighbour
    // is a solid white wall, with no pane between it and the camera.
    fill(&scene, [3., 2.5, -0.52], [3.125, 6., 0.52], 5)?;
    fill(&scene, [7.75, 2.5, -2.5], [8., 6., -1.], 1)?;
    fill(&scene, [7.75, 2.5, 1.], [8., 6., 2.5], 1)?;
    let mut plaster = scene.material_definition("plaster")?;
    plaster.finish = Some(Finish {
        roughness: 0.84,
        f0: 0.04,
    });
    let (change, _) = scene.material_change("plaster", &plaster)?;
    scene.apply(change)?;
    let mut gpu = Gpu::new(false)?;
    let mut r = HeadlessRenderer::new(&mut gpu, WIDTH, HEIGHT)?;
    r.inner.set_environment(scene.env());
    let world = upload(&scene, &mut gpu, &mut r)?;
    let mut frame = setup(1.);
    frame.checkerboard = true;
    frame.quarter = true;
    let mut images = vec![];
    for pass in 0..2 {
        if pass == 1 {
            for (id, pattern, size_m) in [
                ("pane", Pattern::Lattice, [0.25, 0.32]),
                ("plaster", Pattern::RunningBond, [0.42, 0.23]),
            ] {
                let mut m = scene.material_definition(id)?;
                m.relief = Some(Relief {
                    pattern,
                    size_m,
                    strength: 1.,
                });
                let (change, _) = scene.material_change(id, &m)?;
                scene.apply(change)?;
            }
        }
        r.inner.set_materials(&mut gpu, scene.materials())?;
        for _ in 0..112 {
            r.render(&gpu, &frame)?;
        }
        images.push(r.read_pixels(&gpu)?);
    }
    // Toggle the display pass in a live renderer. A detailed frame
    // must be measurably different, but the moment the pass is off
    // the undisturbed accumulated image must be available again.
    assert!(r.set_sharpness(&gpu, f32::NAN).is_err());
    r.set_sharpness(&gpu, 1.)?;
    r.render(&gpu, &frame)?;
    let crisp = r.read_pixels(&gpu)?;
    let input = r.read_resolved_pixels(&gpu)?;
    for _ in 0..15 {
        r.render(&gpu, &frame)?;
    }
    r.set_sharpness(&gpu, 0.)?;
    r.render(&gpu, &frame)?;
    let restored = r.read_pixels(&gpu)?;
    let original = r.read_resolved_pixels(&gpu)?;
    world.destroy(&mut gpu);
    r.destroy(&mut gpu);
    let changed = |bytes: &[u8], raw: &[u8]| {
        bytes
            .iter()
            .zip(raw)
            .filter(|(a, b)| a.abs_diff(**b) >= 4)
            .count()
    };
    let (on, off) = (changed(&crisp, &input), changed(&restored, &original));
    eprintln!("native display change {on} channels, later with filter off {off}");
    assert!(
        on > 200 && off == 0 && restored == original,
        "display detail fed back into history"
    );
    let red = |pass: usize, x: u32, y: u32| images[pass][((y * WIDTH + x) * 4) as usize];
    let mut lead = 0;
    let mut clear = 0;
    let mut stone = 0;
    for y in 52..89 {
        for x in 172..212 {
            let delta = i16::from(red(0, x, y)) - i16::from(red(1, x, y));
            lead += usize::from(delta > 16);
            clear += usize::from(delta.abs() < 4);
        }
        for x in 233..254 {
            stone += usize::from(red(0, x, y).abs_diff(red(1, x, y)) > 3);
        }
    }
    eprintln!("resolved glass {clear} leads {lead} shaped masonry {stone}");
    assert!(
        lead > 60 && clear > lead,
        "a tracery with clear glass between the leads"
    );
    assert!(stone > 45, "stone relief disappeared");
    Ok(())
}

#[test]
fn dielectric_finish_edits_use_the_material_upload_without_changing_voxel_data() -> Result<()> {
    use voxel_scene::{
        kinds::{Finish, Look},
        Cost,
    };
    let mut scene = room()?;
    let initial = scene.material_definition("plaster")?;
    let mut value = initial.clone();
    let key = scene.cache_key("near", 0.001);
    let before = scene.materials().gpu_bytes().to_owned();
    assert!(!scene.materials().has_finishes());
    for (roughness, f0) in [(-0.01, 0.), (1.05, 0.), (f32::NAN, 0.), (1., 1.2)] {
        value.finish = Some(Finish { roughness, f0 });
        assert!(scene.material_change("plaster", &value).is_err());
    }
    value.finish = Some(Finish {
        roughness: 0.4,
        f0: 0.05,
    });
    let mut pane = scene.material_definition("pane")?;
    assert!(matches!(pane.look, Look::Clear { .. }));
    pane.finish = value.finish;
    assert!(scene.material_change("pane", &pane).is_err());
    let (set, cost) = scene.material_change("plaster", &value)?;
    assert_eq!(cost, Cost::Reupload);
    scene.drain();
    let undo = scene.apply(set)?;
    assert_eq!(scene.material_definition("plaster")?, value);
    assert_eq!(scene.drain(), vec![Cost::Reupload]);
    assert_eq!(scene.cache_key("near", 0.001), key);
    assert!(scene.materials().has_finishes());
    assert_ne!(scene.materials().gpu_bytes(), before);
    let (clear, _) = scene.material_change("plaster", &initial)?;
    let redo = scene.apply(clear)?;
    assert_eq!(scene.materials().gpu_bytes(), before);
    scene.apply(redo)?;
    scene.apply(undo)?;
    assert_eq!(scene.material_definition("plaster")?, initial);
    Ok(())
}

#[test]
#[ignore = "requires Vulkan and the shared GPU measurement slot"]
fn opaque_finish_receives_coloured_daylight_without_lamps_or_emitters() -> Result<()> {
    use voxel_scene::kinds::Finish;
    let mut scene = room()?;
    // Roof light above a red panel. The sun is behind the side receiver,
    // so it can only get red light from the panel by a diffuse bounce.
    fill(&scene, [8., 1., -3.], [9., 7., 2.5], 2)?;
    fill(&scene, [4., 7., -3.], [8., 8., 2.5], 0)?;
    let mut clay = scene.material_definition("ceramic")?;
    clay.finish = Some(Finish {
        roughness: 0.87,
        f0: 0.018,
    });
    let (glaze, _) = scene.material_change("ceramic", &clay)?;
    scene.apply(glaze)?;
    let mut gpu = Gpu::new(false)?;
    let mut r = HeadlessRenderer::new(&mut gpu, WIDTH, HEIGHT)?;
    let mut env = scene.env();
    env.sun_intensity = 1.5;
    env.sun_dir = glam::Vec3::new(-0.55, 0.91, 0.13).normalize();
    env.haze = 0.;
    r.inner.set_environment(env);
    let world = upload(&scene, &mut gpu, &mut r)?;
    r.inner.set_materials(&mut gpu, scene.materials())?;
    let uncoated = capture(&gpu, &mut r, "plain", 1.)?[2];

    let mut finish = scene.material_definition("plaster")?;
    finish.finish = Some(Finish {
        roughness: 0.81,
        f0: 0.027,
    });
    let (change, _) = scene.material_change("plaster", &finish)?;
    let undo = scene.apply(change)?;
    assert!(!scene.materials().has_emission());
    r.inner.set_materials(&mut gpu, scene.materials())?;
    let [panel, reflection, finished] = capture(&gpu, &mut r, "indirect", 1.)?;
    scene.apply(undo)?;
    r.inner.set_materials(&mut gpu, scene.materials())?;
    let reverted = capture(&gpu, &mut r, "reverted", 1.)?[2];
    // Same diffuse finish, but hide the panel behind a black shutter.
    let (set, _) = scene.material_change("plaster", &finish)?;
    scene.apply(set)?;
    r.inner.set_materials(&mut gpu, scene.materials())?;
    fill(&scene, [7.875, 1., -3.], [8., 7., 2.5], 4)?;
    refresh(&scene, &mut gpu, &world)?;
    r.inner.note_changed_box([638, 16, 464], [639, 111, 551]);
    let [closed, _, shaded] = capture(&gpu, &mut r, "screened", 1.)?;
    world.destroy(&mut gpu);
    r.destroy(&mut gpu);
    // One voxel on the panel covers just over one pixel. The block
    // normal inherited from the flat source points up. Using it for
    // either probe sends sunlight into the wall instead of out of it.
    assert!(panel[0] > 180. && reflection[0] > 170. && closed[0] < 10.);
    assert!(finished[0] - shaded[0] > 8., "{finished:?}, {shaded:?}");
    assert!(finished[0] - finished[2] > shaded[0] - shaded[2] + 7.);
    for i in 0..3 {
        assert!((uncoated[i] - reverted[i]).abs() < 5.);
    }
    Ok(())
}

#[test]
#[ignore = "requires Vulkan and the shared GPU measurement slot"]
fn a_local_bank_only_scatters_on_segments_that_cross_it() -> Result<()> {
    use voxel_engine::atmosphere::MistBank;

    let scene = room()?;
    let mut gpu = Gpu::new(false)?;
    let mut r = HeadlessRenderer::new(&mut gpu, WIDTH, HEIGHT)?;
    let world = upload(&scene, &mut gpu, &mut r)?;
    r.inner.set_materials(&mut gpu, scene.materials())?;
    let mut env = scene.env();
    env.sun_intensity = 1.2;
    let mut read = |tag: &str, center: Option<DVec3>| -> Result<[[f64; 3]; 3]> {
        env.mist = center.map(|center| MistBank {
            center,
            radii: glam::Vec3::new(0.53, 0.221, 0.42),
            extinction: 2.2,
        });
        r.inner.set_environment(env);
        capture(&gpu, &mut r, tag, 1.)
    };
    let before = read("empty", None)?;
    // At x=34 the direct ray is 3.5 m high, the returning leg of
    // the reflected ray 2.75 m. Keep both clear of the other bank.
    let bank = read("bank", Some(DVec3::new(34., 3.5, 32.)))?;
    let low = read("low", Some(DVec3::new(34., 2.75, 32.)))?;
    let past = read("beyond", Some(DVec3::new(43., 5.75, 32.)))?;
    let again = read("cleared", None)?;
    world.destroy(&mut gpu);
    r.destroy(&mut gpu);
    let delta = |a: [f64; 3], b: [f64; 3]| {
        a.into_iter()
            .zip(b)
            .map(|(a, b)| (a - b).abs())
            .fold(0., f64::max)
    };
    // The ray to the panel passes through the bank, while its
    // reflection and the white side wall miss it on both legs.
    assert!(delta(before[0], bank[0]) > 24., "{before:?}, {bank:?}");
    assert!(delta(before[1], low[1]) > 24., "{before:?}, {low:?}");
    for i in 0..3 {
        if i != 1 {
            assert!(delta(before[i], low[i]) < 4.);
        }
        if i != 0 {
            assert!(delta(before[i], bank[i]) < 4.);
        }
        assert!(delta(before[i], past[i]) < 4.);
        assert!(delta(before[i], again[i]) < 4.);
    }
    Ok(())
}

#[test]
#[ignore = "requires Vulkan and the shared GPU measurement slot"]
fn a_lamp_colours_a_nearby_wall_outside_its_direct_radius_and_can_leave() -> Result<()> {
    use voxel_engine::local_light::PointLight;
    use voxel_scene::kinds::Finish;
    let mut scene = room()?;
    fill(&scene, [8., 1., -3.], [9., 7., 2.5], 2)?;
    let mut plaster = scene.material_definition("plaster")?;
    plaster.finish = Some(Finish {
        roughness: 0.84,
        f0: 0.018,
    });
    let (change, _) = scene.material_change("plaster", &plaster)?;
    scene.apply(change)?;
    let mut gpu = Gpu::new(false)?;
    let mut r = HeadlessRenderer::new(&mut gpu, WIDTH, HEIGHT)?;
    let mut env = scene.env();
    env.sun_intensity = 0.;
    env.haze = 0.;
    r.inner.set_environment(env);
    let world = upload(&scene, &mut gpu, &mut r)?;
    r.inner.set_materials(&mut gpu, scene.materials())?;
    // Every point of the white wall is at z >= 34.5 m. The lamp only
    // reaches z = 34.375 m, so any light it receives came via the panel.
    let lamp = PointLight {
        position: [39.20, 4.3, 32.50],
        color: [1., 1., 1.],
        intensity: 6.,
        radius_m: 1.875,
    };
    let away = PointLight {
        position: [13., 4.3, 32.5],
        ..lamp
    };
    let mut measure = |l, mark| -> Result<_> {
        r.inner.set_local_lights(&mut gpu, &[l])?;
        capture(&gpu, &mut r, mark, 1.)
    };
    let dark = measure(away, "lamp-away")?;
    let light = measure(lamp, "lamp-here")?;
    let after = measure(away, "lamp-gone")?;
    world.destroy(&mut gpu);
    r.destroy(&mut gpu);
    assert!(light[0][0] > 150.);
    let red = light[2][0];
    assert!(red > dark[2][0] + 8. && red > light[2][2] * 2., "{light:?}");
    assert!(after[2][0] < red * 0.25 + 1., "{after:?}");
    Ok(())
}
