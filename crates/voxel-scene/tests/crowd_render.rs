//! Opt-in Vulkan checks covering both unit detail levels and frame parity.
use anyhow::Result;
use glam::{DVec3, Vec2, Vec3};
use std::path::Path;
use voxel_engine::{
    crowd::{Frame, Instance, Model},
    gpu::Gpu,
    gpu_world::GpuWorld,
    headless::{save_png, HeadlessRenderer},
    local_light::PointLight,
    types::{Camera, FrameSetup},
};
use voxel_scene::{OpenOptions, Overrides, Registry, Scene};

fn scene(site: DVec3) -> Result<Scene> {
    let file =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/scenes/muster/muster.scene.ron");
    Scene::read(
        &file,
        &Registry::core(),
        &Overrides {
            anchor: Some(site.to_array()),
            ..Default::default()
        },
    )
}

fn world(scene: &Scene, gpu: &mut Gpu, r: &mut HeadlessRenderer) -> Result<GpuWorld> {
    let built = scene.build_voxels(&OpenOptions {
        cache_dir: std::env::temp_dir().join("lv-formation-tests"),
        gen_angle: 0.001,
        quick: None,
    })?;
    let gpu_world = GpuWorld::new(gpu, &built.world, 64, 256)?;
    r.inner.bind_world(
        gpu,
        &gpu_world.nodes,
        &gpu_world.mats,
        &gpu_world.normals,
        built.info,
    );
    r.inner.set_materials(gpu, scene.materials())?;
    r.inner.set_environment(scene.env());
    Ok(gpu_world)
}

fn setup(camera: Camera) -> FrameSetup {
    FrameSetup {
        camera,
        lod_bias: 1.,
        debug: 0.,
        beam: false,
        checkerboard: false,
        quarter: true,
        eighth: false,
        sixteenth: false,
        temporal_start: true,
        eye_submerged: false,
        clearance_vox: 12.,
        time_s: 0.,
    }
}

fn draw(
    r: &mut HeadlessRenderer,
    gpu: &Gpu,
    camera: Camera,
    frame: Option<&Frame>,
    name: &str,
) -> Result<Vec<u8>> {
    // Compare at the same Halton ray offset on either side of a draw.
    for _ in 0..8 {
        if let Some(f) = frame {
            r.set_crowd_frame(f)?;
        }
        r.render(gpu, &setup(camera))?;
    }
    let pixels = r.read_pixels(gpu)?;
    if let Some(dir) = std::env::var_os("LV_MUSTER_IMAGES") {
        std::fs::create_dir_all(&dir)?;
        save_png(
            &Path::new(&dir).join(format!("{}-{name}.png", camera.pos.x as i64)),
            r.inner.width,
            r.inner.height,
            &pixels,
        )?;
    }
    Ok(pixels)
}

fn mask(a: &[u8], b: &[u8]) -> Vec<bool> {
    a.chunks_exact(4)
        .zip(b.chunks_exact(4))
        .map(|(p, q)| p.iter().zip(q).any(|(&x, &y)| x.abs_diff(y) > 30))
        .collect()
}
fn diff(a: &[u8], b: &[u8]) -> usize {
    mask(a, b).into_iter().filter(|x| *x).count()
}

const SMALL: [u32; 2] = [641, 407];
fn view(models: &[Model], camera: Camera, units: &[Instance]) -> Result<Frame> {
    let mut frame = Frame::default();
    let mut out = frame.begin(models, camera, SMALL)?;
    for &u in units {
        out.push(0, u);
    }
    Ok(frame)
}

#[test]
#[ignore = "requires Vulkan"]
fn geometry_depth_lighting_and_clearing_at_both_world_signs() -> Result<()> {
    let mut gpu = Gpu::new(false)?;
    let crowd = scene(DVec3::ZERO)?.crowd()?;
    let mut silhouettes = Vec::new();
    let models = crowd.models();
    for x in [-2_000_000., 2_000_000.] {
        let root = DVec3::new(x, 8., -x);
        let eye = root + DVec3::new(3.75, 1., 0.);
        let scene = scene(eye)?;
        let mut r = HeadlessRenderer::new(&mut gpu, SMALL[0], SMALL[1])?;
        let terrain = world(&scene, &mut gpu, &mut r)?;
        let camera = Camera {
            pos: eye,
            yaw: std::f32::consts::PI,
            pitch: 0.,
            fov_y: 38f32.to_radians(),
        };
        let actor = Instance {
            at: root,
            facing: Vec2::X,
            phase: 0.,
            uniform: [0, 0],
            selected: false,
        };
        let near = view(models, camera, &[actor])?;
        assert_eq!(near.counts().geometry, 1);
        assert!(r.set_crowd_frame(&near).is_err());
        r.set_crowd(&mut gpu, models, 1)?;
        let over = view(models, camera, &[actor; 100])?;
        assert!(r.set_crowd_frame(&over).is_err());
        let blank = draw(&mut r, &gpu, camera, None, "empty")?;
        let floor = r.read_world_depth(&gpu)?;
        assert_eq!(floor.len(), blank.len() / 4);
        assert!(floor[(SMALL[0] / 2) as usize].is_infinite());
        let bottom = floor[(SMALL[0] * (SMALL[1] - 1) + SMALL[0] / 2) as usize];
        assert!(
            (bottom - 1. / 19f32.to_radians().sin()).abs() < 0.08,
            "floor distance {bottom}"
        );
        let first = draw(&mut r, &gpu, camera, Some(&near), "near")?;
        let after = r.read_world_depth(&gpu)?;
        let changed = floor.iter().zip(&after).filter(|(a, b)| a != b).count();
        assert_eq!(changed, 0, "an overlay changed the world depth");
        let step = view(
            models,
            camera,
            &[Instance {
                phase: 0.25,
                ..actor
            }],
        )?;
        let moved = draw(&mut r, &gpu, camera, Some(&step), "moved")?;
        let blue = Instance {
            uniform: [
                scene.material("shell").unwrap(),
                scene.material("indigo").unwrap(),
            ],
            ..actor
        };
        let tint = view(models, camera, &[blue])?;
        let tinted = draw(&mut r, &gpu, camera, Some(&tint), "tinted")?;
        let hidden = view(
            models,
            camera,
            &[Instance {
                at: root - DVec3::Y * 2.5,
                ..actor
            }],
        )?;
        let below = draw(&mut r, &gpu, camera, Some(&hidden), "below")?;
        let cleared = draw(&mut r, &gpu, camera, None, "clear")?;
        eprintln!(
            "site {x}: visible {} moved {} tint {} buried {} clear {}",
            diff(&first, &blank),
            diff(&moved, &first),
            diff(&first, &tinted),
            diff(&blank, &below),
            diff(&blank, &cleared)
        );
        assert!(diff(&first, &blank) > 10_000);
        assert!(diff(&moved, &first) > 1_000);
        assert!(diff(&first, &tinted) > 2_000);
        assert!(diff(&blank, &below) < 100);
        assert!(diff(&blank, &cleared) < 100);
        silhouettes.push(mask(&first, &blank));

        let mut night = scene.env();
        night.sun_dir = -Vec3::Y;
        night.haze = 0.;
        r.inner.set_environment(night);
        let night_background = draw(&mut r, &gpu, camera, None, "night")?;
        let unlit = draw(&mut r, &gpu, camera, Some(&near), "dark")?;
        r.inner.set_local_lights(
            &mut gpu,
            &[PointLight {
                position: (root + DVec3::new(1., 1.5, 0.)).to_array(),
                color: [1., 0.9, 0.2],
                intensity: 14.,
                radius_m: 3.,
            }],
        )?;
        let lit = draw(&mut r, &gpu, camera, Some(&near), "lit")?;
        let changed = mask(&lit, &unlit)
            .into_iter()
            .zip(mask(&unlit, &night_background))
            .zip(silhouettes.last().unwrap())
            .filter(|((a, b), day)| *a && *b && **day)
            .count();
        eprintln!("night lit {changed}");
        assert!(changed > 500);
        r.set_crowd(&mut gpu, &[], 0)?;
        assert!(r.set_crowd_frame(&near).is_err());
        r.destroy(&mut gpu);
        terrain.destroy(&mut gpu);
    }
    let disagree = silhouettes[0]
        .iter()
        .zip(&silhouettes[1])
        .filter(|(a, b)| a != b)
        .count();
    assert!(disagree < 80, "signed site silhouette mismatch: {disagree}");
    Ok(())
}

#[test]
#[ignore = "requires Vulkan"]
fn overview_changes_every_company_and_restores_the_ground() -> Result<()> {
    let mut gpu = Gpu::new(false)?;
    let camera = Camera {
        pos: DVec3::new(366., 274., 512.),
        yaw: 0.,
        pitch: (-66.5_f32).to_radians(),
        fov_y: 60_f32.to_radians(),
    };
    let scene = scene(camera.pos)?;
    let mut units = scene.crowd()?;
    let mut r = HeadlessRenderer::new(&mut gpu, 2560, 1440)?;
    let terrain = world(&scene, &mut gpu, &mut r)?;
    r.set_crowd(&mut gpu, units.models(), units.len())?;
    let mut frame = Frame::default();
    // Let the ground finish its first stationary footprint (eight
    // samples in each of four phases). Otherwise frame 8 vs frame 32
    // measures the same change on a completely empty field. Only warm
    // before the reference, never between removing the crowd and
    // checking for its imprint.
    for _ in 0..32 {
        r.render(&gpu, &setup(camera))?;
    }
    let background = draw(&mut r, &gpu, camera, None, "empty")?;
    units.frame(camera, [2560, 1440], 1., &mut frame)?;
    assert_eq!(frame.counts().distant, 32768);
    let start = draw(&mut r, &gpu, camera, Some(&frame), "overview")?;
    // Retain a deterministic sample of feet to verify every formation
    // made it to pixels, including the last instance of each draw.
    let feet: Vec<_> = units
        .world()
        .read::<voxel_scene::crowd::Unit>()
        .iter()
        .filter(|(_, u)| u.slot() % 17 == 0 || u.slot() == 2047)
        .map(|(_, u)| u.position())
        .collect();
    units.seek_patrol(129, 1. / 60.)?;
    units.frame(camera, [2560, 1440], 0.7, &mut frame)?;
    let marched = draw(&mut r, &gpu, camera, Some(&frame), "marched")?;
    let cleared = draw(&mut r, &gpu, camera, None, "removed")?;
    r.destroy(&mut gpu);
    terrain.destroy(&mut gpu);
    let shape = mask(&start, &background);
    let motion = diff(&start, &marched);
    let residual = diff(&background, &cleared);
    let visible = shape.iter().filter(|c| **c).count();
    eprintln!("overview {visible} visible, {motion} changed, {residual} residual");
    assert!(visible > 150_000 && motion > 100_000 && residual < 500);
    let basis = camera.basis();
    let mut covered = 0;
    for foot in &feet {
        let center = (*foot - camera.pos + DVec3::Y).as_vec3();
        let scale = 720. / ((camera.fov_y * 0.5).tan() * center.dot(basis.z_axis));
        let x = (1280. + scale * center.dot(basis.x_axis)) as usize;
        let y = (720. - scale * center.dot(basis.y_axis)) as usize;
        if (y - 2..=y + 2).any(|j| (x - 2..=x + 2).any(|i| shape[i + j * 2560])) {
            covered += 1;
        }
    }
    eprintln!("covered {covered} / {}", feet.len());
    assert!(covered * 100 >= feet.len() * 99);
    Ok(())
}

#[test]
#[ignore = "requires Vulkan"]
fn live_pose_offsets_and_scales_are_independent_on_both_frames() -> Result<()> {
    use voxel_engine::crowd::{PartTransform, Pose, SAMPLES};
    let mut gpu = Gpu::new(false)?;
    let root = DVec3::new(-2000000., 8., 2000000.);
    let eye = root + DVec3::new(3.75, 1., 0.);
    let scene = scene(eye)?;
    let camera = Camera {
        pos: eye,
        yaw: std::f32::consts::PI,
        pitch: 0.,
        fov_y: 38f32.to_radians(),
    };
    let cell = scene.material("shell").unwrap();
    let mut model = Model::bake(
        &[([6, 8, 4], &[cell; 192])],
        &[Pose {
            translation: Vec3::new(-0.1875, 0.96, -0.125),
            rotation: glam::Quat::IDENTITY,
        }; SAMPLES],
    )?;
    model.reserve_poses(2, 0.6)?;
    let models = [model];
    let mut r = HeadlessRenderer::new(&mut gpu, SMALL[0], SMALL[1])?;
    let terrain = world(&scene, &mut gpu, &mut r)?;
    r.set_crowd(&mut gpu, &models, 3)?;
    let blank = draw(&mut r, &gpu, camera, None, "live-empty")?;
    let mut f = Frame::default();
    let mut areas = Vec::new();
    for step in 0..6 {
        let mut out = f.begin(&models, camera, SMALL)?;
        for side in [-1, 0, 1] {
            let instance = Instance {
                at: root + DVec3::Z * f64::from(side),
                facing: Vec2::X,
                phase: 0.25,
                uniform: [0; 2],
                selected: false,
            };
            if side == 0 {
                out.push(0, instance);
            } else {
                let tall = (step % 2 == 0) == (side < 0);
                out.push_posed(0, instance, Vec2::ZERO, 0, |parts| {
                    parts[0] = PartTransform::scaled(
                        Pose {
                            translation: Vec3::new(-0.1875, 1., -0.125),
                            rotation: glam::Quat::IDENTITY,
                        },
                        Vec3::new(1., if tall { 1.64 } else { 0.3 }, 1.),
                    );
                });
            }
        }
        r.set_crowd_frame(&f)?;
        r.render(&gpu, &setup(camera))?;
        let pixels = r.read_pixels(&gpu)?;
        // Above the horizon. A floor shadow cannot affect this count.
        let mut columns = [0usize; 3];
        for (i, differs) in mask(&blank, &pixels)
            .into_iter()
            .take((SMALL[0] * SMALL[1] / 2) as usize)
            .enumerate()
        {
            if differs {
                let x = i % SMALL[0] as usize;
                columns[usize::from(x > 242) + usize::from(x > 398)] += 1;
            }
        }
        areas.push(columns);
    }
    r.destroy(&mut gpu);
    terrain.destroy(&mut gpu);
    for a in &areas {
        // The outer boxes expose a side as well as their fronts. The
        // projected area ratio follows their heights (1.64 / 0.30).
        let (low, high) = (a[0].min(a[2]), a[0].max(a[2]));
        assert!((2500..3700).contains(&a[1]), "{areas:?}");
        assert!(
            (1000..1550).contains(&low) && (6400..8150).contains(&high),
            "{areas:?}"
        );
        assert!(
            (5.0..6.0).contains(&(high as f32 / low as f32)),
            "{areas:?}"
        );
    }
    for pair in areas.windows(2) {
        assert_ne!(
            pair[0][0] > pair[0][2],
            pair[1][0] > pair[1][2],
            "{areas:?}"
        );
    }
    Ok(())
}

/// A palette may name colours entirely outside the scene's materials.
/// The roof and bare ground below are ordinary edits to the same terrain.
#[test]
#[ignore = "requires Vulkan"]
fn painted_instances_keep_the_palette_and_overhead_shadow_across_detail_levels() -> Result<()> {
    use voxel_engine::crowd::{Paint, Part, Pose, SAMPLES};
    use voxel_engine::edit::Shape;
    let mut gpu = Gpu::new(false)?;
    let site = DVec3::new(496., 8., 512.);
    let scene = scene(site)?;
    let covered = site + 32. * DVec3::Z;
    let origin = (covered * 16.).as_i64vec3();
    scene.voxels()?.edit(|layer| {
        layer.fill(
            Shape::Box {
                lo: (origin + glam::I64Vec3::new(-96, 40, -96)).to_array(),
                hi: (origin + glam::I64Vec3::new(95, 43, 95)).to_array(),
            },
            1,
        )
    });
    let pose = Pose {
        translation: Vec3::new(-0.25, 0.5, -0.25),
        rotation: glam::Quat::IDENTITY,
    };
    let make = || -> Result<(Model, u16)> {
        let mut model = Model::bake_sculpted(
            &[Part {
                dims: [8, 16, 8],
                cells: &[223; 1024],
                voxel_size_m: 1. / 16.,
            }],
            &[pose; SAMPLES],
            1,
            &[0.6],
        )?;
        // A finer patch with a canted upper half. The palette and the
        // overhead shadow must work on all three surfaces.
        model.refine(0.013, |near| {
            let grid = Part {
                dims: [4, 8, 4],
                cells: &[223; 128],
                voxel_size_m: 0.125,
            };
            near.stamp(0, grid, 0.24, [&[], &[4], &[]], |[x, y, z]| {
                Vec3::new(
                    x as f32,
                    y as f32,
                    z as f32 + 0.025 * y.saturating_sub(4) as f32,
                ) * 0.125
            })
        })?;
        let blue = model.add_palette(&[[223, 224]])?;
        for (id, albedo) in [
            (223, Vec3::new(0.65, 0.08, 0.05)),
            (224, Vec3::new(0.07, 0.09, 0.73)),
        ] {
            model.set_carved_paint(
                id,
                Paint {
                    albedo,
                    roughness: 0.8,
                    f0: 0.03,
                    wrap: 0.05,
                },
            )?;
        }
        Ok((model, blue))
    };
    let (mut model, blue) = make()?;
    model.reserve_poses(2, 0.)?;
    let models = [model, make()?.0.into_components()?];
    let mut r = HeadlessRenderer::new(&mut gpu, SMALL[0], SMALL[1])?;
    let terrain = world(&scene, &mut gpu, &mut r)?;
    let mut sky = scene.env();
    // Keep direct light off the sampled face in both cases.
    sky.sun_dir = Vec3::new(-1., 1., 0.).normalize();
    r.inner.set_environment(sky);
    r.set_crowd(&mut gpu, &models, 7)?;
    for range in [4., 11., 31.] {
        let mut samples = Vec::new();
        for (name, at, palette) in [
            ("red", site, 0),
            ("azure", site, blue),
            ("shelter", covered, blue),
        ] {
            let camera = Camera {
                pos: at + DVec3::new(range, 1., 0.),
                yaw: std::f32::consts::PI,
                pitch: 0.,
                fov_y: 38f32.to_radians(),
            };
            let mut f = Frame::default();
            let actor = Instance {
                at,
                facing: Vec2::X,
                phase: 0.,
                uniform: [0; 2],
                selected: false,
            };
            f.begin(&models, camera, SMALL)?
                .push_with_palette(0, actor, Vec2::ZERO, palette);
            assert_eq!(f.counts().geometry, usize::from(range < 20.));
            assert_eq!(
                f.geometry_triangles(&models),
                if range < 6. {
                    20
                } else if range < 20. {
                    12
                } else {
                    0
                }
            );
            let pixels = draw(&mut r, &gpu, camera, Some(&f), name)?;
            // The interchangeable piece must give the same silhouette,
            // lighting, colour and depth as the monolithic version.
            let posed = f.begin(&models, camera, SMALL)?.assemble(
                0,
                1,
                actor,
                Vec2::ZERO,
                palette,
                2,
                |assembly| {
                    // Move the part and cancel the displacement in the
                    // vertex shader. All resolutions should agree on the
                    // part origin, including when GPU buffers flip.
                    let displaced = Pose {
                        translation: pose.translation + Vec3::Z * 0.125,
                        ..pose
                    };
                    let sections = [-1., 0.25, 2.].map(|height| voxel_engine::crowd::Section {
                        height,
                        offset: Vec2::new(0., -0.125),
                        scale: Vec2::ONE,
                    });
                    assembly.shape(0, displaced.into(), sections);
                },
            );
            assert_eq!(posed, range < 20.);
            let worn = draw(&mut r, &gpu, camera, Some(&f), &format!("worn-{name}"))?;
            // The sheltered ground and ceiling are still accumulating
            // indirect light. Compare the union of the two painted masks.
            let painted = |p: &[u8]| {
                let [a, b] = if palette == 0 { [0, 2] } else { [2, 0] };
                p[a] as u16 > 2 * u16::from(p[b].max(p[1]))
            };
            let mut area = 0;
            let mut worst = 0;
            for (a, b) in pixels.chunks_exact(4).zip(worn.chunks_exact(4)) {
                if painted(a) || painted(b) {
                    area += 1;
                    for k in 0..3 {
                        worst = worst.max(a[k].abs_diff(b[k]));
                    }
                }
            }
            assert!(
                area >= 80 && worst <= 1,
                "{range}m {name} area {area}, largest difference {worst}"
            );
            if posed {
                // Override an opposite colour on the parent. A library
                // palette followed by a uniform can also restore red.
                let dye = if palette == 0 { [224, 223] } else { [0, 0] };
                assert!(f.begin(&models, camera, SMALL)?.assemble(
                    0,
                    1,
                    actor,
                    Vec2::ZERO,
                    blue - palette,
                    2,
                    |p| p.with_palette(blue, dye, |place| place(0, pose.into())),
                ));
                let tinted = draw(&mut r, &gpu, camera, Some(&f), &format!("trim-{name}"))?;
                let at = (203 * SMALL[0] as usize + 320) * 4;
                assert!(painted(&tinted[at..]), "{name} attachment at {range} m");
                for channel in at..at + 3 {
                    assert!(worn[channel].abs_diff(tinted[channel]) <= 1);
                }
            }
            let mut rgb = [0u32; 3];
            for y in 202..205 {
                for x in 319..322 {
                    for i in 0..3 {
                        rgb[i] += u32::from(pixels[(y * 641 + x) * 4 + i]);
                    }
                }
            }
            samples.push(rgb.map(|v| v / 9));
            if name == "azure" {
                // Half-scale must occupy roughly a quarter as many
                // pixels in both the assembled and the atlas paths.
                let live = f.begin(&models, camera, SMALL)?.assemble_scaled(
                    0,
                    1,
                    actor,
                    Vec2::ZERO,
                    palette,
                    0.5,
                    1,
                    |parts| parts.place(0, pose.into()),
                );
                assert_eq!(live, range == 4.);
                let scaled = draw(&mut r, &gpu, camera, Some(&f), "small")?;
                let measure = |image: &[u8]| image.chunks_exact(4).filter(|p| painted(p)).count();
                let ratio = measure(&scaled) as f32 / area as f32;
                assert!((0.14..0.39).contains(&ratio), "{range}m ratio {ratio}");
                f.begin(&models, camera, SMALL)?
                    .push_scaled(0, actor, Vec2::ZERO, palette, 0.5);
                let baked = draw(&mut r, &gpu, camera, Some(&f), "small-baked")?;
                assert_eq!(measure(&scaled), measure(&baked));
            }
            if range == 4. && name == "red" {
                // Even on the first lamp-only frame we need the fine
                // surface and a valid descriptor for its contact map.
                let mut night = scene.env();
                night.sun_dir = -Vec3::Y;
                r.inner.set_environment(night);
                let unlit = draw(&mut r, &gpu, camera, Some(&f), "carved-night")?;
                assert_ne!(unlit, worn);
                let mut sky = scene.env();
                sky.sun_dir = Vec3::new(-1., 1., 0.).normalize();
                r.inner.set_environment(sky);
            }
        }
        eprintln!("paint at {range}m: {samples:?}");
        assert!(samples[0][0] > 2 * samples[0][2]);
        assert!(samples[1][2] > 2 * samples[1][0]);
        assert!(samples[1][2] > samples[2][2] + 24);
    }
    // Red passes between a blue subject and the camera. A coarse screen
    // door pattern would alternate between almost pure red and pure blue
    // in the middle of two perfectly flat faces.
    let camera = Camera {
        pos: site + DVec3::new(4., 1., 0.),
        yaw: std::f32::consts::PI,
        pitch: 0.,
        fov_y: 38f32.to_radians(),
    };
    let subject = Instance {
        at: site,
        facing: Vec2::X,
        phase: 0.,
        uniform: [0; 2],
        selected: false,
    };
    for (side, protected, name) in [
        (0., false, "opaque"),
        (0., true, "hidden"),
        (0.127, true, "crossing"),
    ] {
        let mut f = Frame::default();
        let mut view = f.begin(&models, camera, SMALL)?;
        if protected {
            view.keep_in_view(site, 1., 0.2);
        }
        view.push_with_palette(0, subject, Vec2::ZERO, blue);
        view.push(
            0,
            Instance {
                at: site + DVec3::new(1.6, 0., side),
                ..subject
            },
        );
        let image = draw(&mut r, &gpu, camera, Some(&f), name)?;
        let mut lo = i16::MAX;
        let mut hi = i16::MIN;
        for y in 194..212 {
            for x in 311..329 {
                let p = (y * SMALL[0] as usize + x) * 4;
                let signal = i16::from(image[p]) - i16::from(image[p + 2]);
                lo = lo.min(signal);
                hi = hi.max(signal);
            }
        }
        eprintln!("sight {name}: {lo}..{hi}");
        assert!(hi - lo < 30, "grain across {name} face: {lo}..{hi}");
        if !protected {
            assert!(lo > 20);
        } else if side == 0. {
            assert!(hi < -20);
        }
    }
    r.destroy(&mut gpu);
    terrain.destroy(&mut gpu);
    Ok(())
}

/// The upper part can move without the lower part. At y=1m the
/// receiver looks straight at the camera. Its only possible overhead
/// caster is the moving plate, out of the sampled rows on screen.
#[test]
#[ignore = "requires Vulkan"]
fn nearby_surface_shadows_the_current_pose_only() -> Result<()> {
    use voxel_engine::crowd::{Part, PartTransform, Pose, SAMPLES};
    let mut gpu = Gpu::new(false)?;
    let site = DVec3::new(-2000000., 8., 2000000.);
    let camera = Camera {
        pos: site + DVec3::new(2.5, 1., 0.),
        yaw: std::f32::consts::PI,
        pitch: 0.,
        fov_y: 38f32.to_radians(),
    };
    let scene = scene(camera.pos)?;
    let cell = scene.material("shell").unwrap();
    let block = Part {
        dims: [4, 8, 8],
        cells: &[cell; 256],
        voxel_size_m: 0.0625,
    };
    let plate = Part {
        dims: [10, 1, 8],
        cells: &[cell; 80],
        voxel_size_m: 0.0625,
    };
    let wall = Pose {
        translation: Vec3::new(-0.25, 0.75, -0.25),
        rotation: glam::Quat::IDENTITY,
    };
    let lip = Pose {
        translation: Vec3::new(-0.125, 1.29, -0.25),
        ..wall
    };
    let mut model = Model::bake_parts(&[block, plate], &[wall, lip].repeat(SAMPLES))?;
    model.reserve_poses(1, 0.55)?;
    model.refine(0.011, |surface| {
        surface.stamp(1, plate, 0., [&[]; 3], |p| {
            Vec3::from(p.map(|v| v as f32)) * 0.0625
        })
    })?;
    let models = [model];
    let mut r = HeadlessRenderer::new(&mut gpu, SMALL[0], SMALL[1])?;
    let terrain = world(&scene, &mut gpu, &mut r)?;
    let mut sky = scene.env();
    sky.sun_dir = Vec3::new(1., 1., 0.).normalize();
    r.inner.set_environment(sky);
    r.set_crowd(&mut gpu, &models, 1)?;
    let mut frame = Frame::default();
    let mut energy = Vec::new();
    for offset in [0., 0., 0.59, 0.59, 0., 0.59, 0.] {
        let mut draw = frame.begin(&models, camera, SMALL)?;
        let figure = Instance {
            at: site,
            facing: Vec2::X,
            phase: 0.,
            uniform: [0; 2],
            selected: false,
        };
        assert!(draw.push_posed(0, figure, Vec2::ZERO, 0, |parts| {
            parts[0] = PartTransform::from(wall);
            parts[1] = PartTransform::from(Pose {
                translation: lip.translation + offset * Vec3::Z,
                ..lip
            });
        }));
        r.set_crowd_frame(&frame)?;
        r.render(&gpu, &setup(camera))?;
        let image = r.read_pixels(&gpu)?;
        let mut light = 0u32;
        for y in 194..212 {
            for x in 311..329 {
                let i = (y * SMALL[0] as usize + x) * 4;
                light += image[i..i + 3].iter().copied().map(u32::from).sum::<u32>();
            }
        }
        energy.push(light / (18 * 18 * 3));
    }
    r.destroy(&mut gpu);
    terrain.destroy(&mut gpu);
    eprintln!("moving shade: {energy:?}");
    for (i, &light) in energy.iter().enumerate() {
        if matches!(i, 2 | 3 | 5) {
            assert!(light > energy[0] + 16);
        } else {
            assert!(light.abs_diff(energy[0]) < 3);
        }
    }
    Ok(())
}

/// At sixteen pixels high, each pair of narrow bands fills a pixel. A
/// single centre sample makes the whole coat flash as it moves a little.
#[test]
#[ignore = "requires Vulkan with four-sample crowd coverage"]
fn distant_paint_resolves_inside_the_silhouette_as_the_actor_moves() -> Result<()> {
    use voxel_engine::crowd::{Paint, Part, Pose, SAMPLES};
    let mut gpu = Gpu::new(false)?;
    let site = DVec3::new(496., 8., 512.);
    let scene = scene(site)?;
    let cells: Vec<_> = (0..16 * 32 * 16)
        .map(|n| 223 + ((n / 16) % 2) as u8)
        .collect();
    let pose = Pose {
        translation: Vec3::new(-0.25, 0.5, -0.25),
        rotation: glam::Quat::IDENTITY,
    };
    let mut model = Model::bake_sculpted(
        &[Part {
            dims: [16, 32, 16],
            cells: &cells,
            voxel_size_m: 1. / 32.,
        }],
        &[pose; SAMPLES],
        1,
        &[0.6],
    )?;
    for (id, albedo) in [(223, Vec3::X), (224, Vec3::Z)] {
        model.set_carved_paint(
            id,
            Paint {
                albedo,
                roughness: 0.8,
                f0: 0.,
                wrap: 0.05,
            },
        )?;
    }
    let models = [model];
    let mut r = HeadlessRenderer::new(&mut gpu, SMALL[0], SMALL[1])?;
    let terrain = world(&scene, &mut gpu, &mut r)?;
    r.set_crowd(&mut gpu, &models, 1)?;
    let fov_y = 38f32.to_radians();
    let distance = SMALL[1] as f64 / (32. * (0.5 * f64::from(fov_y)).tan());
    let camera = Camera {
        pos: site + DVec3::new(distance, 1., 0.),
        yaw: std::f32::consts::PI,
        pitch: 0.,
        fov_y,
    };
    let mut changes = Vec::new();
    for step in [0, 1, 2, 3] {
        let actor = Instance {
            at: site + DVec3::Y * ((f64::from(step) + 0.25) / 64.),
            facing: Vec2::X,
            phase: 0.,
            uniform: [0; 2],
            selected: false,
        };
        let f = view(&models, camera, &[actor])?;
        assert_eq!(f.counts().geometry, 0);
        let image = draw(&mut r, &gpu, camera, Some(&f), &format!("moving-{step}"))?;
        let mut sum = [0; 3];
        for y in 199..209 {
            for x in 318..323 {
                let p = (y * SMALL[0] as usize + x) * 4;
                for k in 0..3 {
                    sum[k] += i32::from(image[p + k]);
                }
            }
        }
        changes.push(sum.map(|x| x / 50));
    }
    r.destroy(&mut gpu);
    terrain.destroy(&mut gpu);
    eprintln!("moving paint {changes:?}");
    for rgb in &changes {
        assert!(
            rgb[0].min(rgb[2]) > rgb[1] + 25,
            "a band vanished {changes:?}"
        );
        assert!(
            (rgb[0] - changes[0][0]).abs() < 12 && (rgb[2] - changes[0][2]).abs() < 12,
            "paint flashed {changes:?}"
        );
    }
    Ok(())
}
