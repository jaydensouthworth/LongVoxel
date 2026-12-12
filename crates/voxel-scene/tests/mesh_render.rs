//! Opt-in Vulkan checks of the integrated skinned triangle path.
use anyhow::Result;
use glam::{DVec3, Quat, Vec3};
use std::path::Path;
use voxel_engine::{
    bodies::BodyInstance,
    edit::Shape,
    gpu::Gpu,
    gpu_world::GpuWorld,
    headless::{save_png, HeadlessRenderer},
    local_light::PointLight,
    mesh::Frame,
    types::{Camera, FrameSetup},
};
use voxel_scene::{mesh::Poses, OpenOptions, Overrides, Registry, Scene};

fn world(scene: &Scene, gpu: &mut Gpu, renderer: &mut HeadlessRenderer) -> Result<GpuWorld> {
    let built = scene.build_voxels(&OpenOptions {
        cache_dir: std::env::temp_dir().join("lv-courier-render"),
        gen_angle: 0.001,
        quick: None,
    })?;
    let world = GpuWorld::new(gpu, &built.world, 64, 256)?;
    renderer
        .inner
        .bind_world(gpu, &world.nodes, &world.mats, &world.normals, built.info);
    Ok(world)
}

fn snap(
    r: &mut HeadlessRenderer,
    gpu: &Gpu,
    setup: &FrameSetup,
    frame: Option<&Frame>,
    name: &str,
) -> Result<Vec<u8>> {
    for _ in 0..6 {
        if let Some(frame) = frame {
            r.set_mesh_frame(frame)?;
        }
        r.render(gpu, setup)?;
    }
    let pixels = r.read_pixels(gpu)?;
    if let Some(path) = std::env::var_os("LV_MESH_IMAGES") {
        std::fs::create_dir_all(&path)?;
        let file = Path::new(&path).join(format!("{}-{name}.png", setup.camera.pos.x as i64));
        save_png(&file, r.inner.width, r.inner.height, &pixels)?;
    }
    Ok(pixels)
}

fn difference(a: &[u8], b: &[u8]) -> usize {
    a.chunks_exact(4)
        .zip(b.chunks_exact(4))
        .filter(|(p, q)| p.iter().zip(*q).any(|(&x, &y)| x.abs_diff(y) > 30))
        .count()
}

#[test]
#[ignore = "requires Vulkan"]
fn posed_meshes_move_share_depth_receive_local_lights_and_leave_no_stale_geometry() -> Result<()> {
    let mut gpu = Gpu::new(false)?;
    let mut masks = Vec::new();
    for x in [-2_000_000., 2_000_000.] {
        let at = DVec3::new(x, 8., -x);
        let eye = at + DVec3::new(3.75, 1., 0.);
        let file = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/scenes/courier/courier.scene.ron");
        let scene = Scene::read(
            &file,
            &Registry::core(),
            &Overrides {
                anchor: Some(eye.to_array()),
                ..Default::default()
            },
        )?;
        let mut actors = scene.meshes()?;
        actors.actors_mut().next().unwrap().root.at = at.to_array();
        let mut r = HeadlessRenderer::new(&mut gpu, 641, 407)?;
        let mut env = scene.env();
        env.sun_dir = Vec3::new(1., 1., 0.5).normalize();
        env.haze = 0.;
        r.inner.set_environment(env);
        let terrain = world(&scene, &mut gpu, &mut r)?;
        r.inner.set_materials(&mut gpu, scene.materials())?;
        let setup = FrameSetup {
            camera: Camera {
                pos: eye,
                yaw: std::f32::consts::PI,
                pitch: 0.,
                fov_y: 38f32.to_radians(),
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
            clearance_vox: 12.,
            time_s: 0.,
        };
        let mut poses = Poses::default();
        actors.pose(0., eye, &mut poses)?;
        assert!(r.set_mesh_frame(poses.frame()).is_err());
        r.set_meshes(
            &mut gpu,
            &[actors.asset("fox").unwrap().geometry()],
            actors.joint_count(),
        )?;
        let background = snap(&mut r, &gpu, &setup, None, "background")?;
        let rest = snap(&mut r, &gpu, &setup, Some(poses.frame()), "rest")?;
        actors.pose(0.30, eye, &mut poses)?;
        let stride = snap(&mut r, &gpu, &setup, Some(poses.frame()), "stride")?;
        // Compare the same palette with no sun projection. This isolates
        // the mesh silhouette from the shadow cast onto the ground.
        assert!(poses.frame().shadow.is_some());
        let unshadowed = Frame {
            joints: poses.frame().joints.clone(),
            batches: poses.frame().batches.clone(),
            shadow: None,
        };
        let unshaded = snap(&mut r, &gpu, &setup, Some(&unshadowed), "no-map")?;
        let removed = snap(&mut r, &gpu, &setup, None, "removed")?;
        let pixels = difference(&unshaded, &removed);
        let motion = difference(&rest, &stride);
        let residual = difference(&background, &removed);
        eprintln!("site {x} visible {pixels}, motion {motion}, residual {residual}");
        let mask: Vec<_> = unshaded
            .chunks_exact(4)
            .zip(removed.chunks_exact(4))
            .map(|(p, q)| p.iter().zip(q).any(|(&x, &y)| x.abs_diff(y) > 30))
            .collect();
        let mut ground = 0;
        let mut on_mesh = 0;
        let mut ground_motion = 0;
        for (i, &on_actor) in mask.iter().enumerate() {
            let p = 4 * i..4 * (i + 1);
            if difference(&stride[p.clone()], &unshaded[p.clone()]) == 0 {
                continue;
            }
            if on_actor {
                on_mesh += 1;
            } else {
                ground += 1;
                if difference(&stride[p.clone()], &rest[p]) != 0 {
                    ground_motion += 1;
                }
            }
        }
        eprintln!("shadowed ground {ground}, changes with motion {ground_motion}, self {on_mesh}");
        masks.push(mask);

        // A fade is evaluated in local space, then the usual skinning,
        // shadowing and selection all share the resulting palette.
        let id = actors.actors()[0].id;
        use voxel_scene::animation::Playback;
        actors.crossfade(id, Playback::new("look"), 0., 0.6)?;
        actors.pose(0.30, eye, &mut poses)?;
        let midway = poses.frame().joints.clone();
        let blended = snap(&mut r, &gpu, &setup, Some(poses.frame()), "blend")?;
        actors.crossfade(id, Playback::new("stride"), 0.30, 0.3)?;
        actors.pose(0.30, eye, &mut poses)?;
        assert_eq!(poses.frame().joints, midway);
        // Take both pictures at the same point in the 32-frame jitter
        // cycle. The six frames in snap finish the cycle.
        for _ in 0..26 {
            r.set_mesh_frame(poses.frame())?;
            r.render(&gpu, &setup)?;
        }
        let retarget = snap(&mut r, &gpu, &setup, Some(poses.frame()), "retarget")?;
        let change = difference(&blended, &stride);
        let jump = difference(&retarget, &blended);
        eprintln!("clip blend changed {change} pixels, interruption changed {jump}");
        assert!(change > 1000 && jump < 40);
        actors.crossfade(id, Playback::new("stride"), 0., 0.)?;
        actors.pose(0.30, eye, &mut poses)?;

        // A full-height mobile voxel box should cover the whole actor.
        let dims = [2, 24, 24];
        r.set_body_models(&[(dims, &vec![1; 2 * 24 * 24])])?;
        r.set_bodies(vec![BodyInstance {
            model: 0.,
            pos: [-1.75, 0., 0.],
            com: [0.0625, 0.75, 0.75],
            rot: Quat::IDENTITY.to_array(),
            ..Default::default()
        }]);
        let body = snap(&mut r, &gpu, &setup, None, "body")?;
        let both = snap(&mut r, &gpu, &setup, Some(poses.frame()), "body-mesh")?;
        // Restrict this check to the original silhouette. Body edges
        // outside the actor can move a pixel with the terrain history.
        let behind = body
            .chunks_exact(4)
            .zip(both.chunks_exact(4))
            .zip(masks.last().unwrap())
            .filter(|((a, b), in_actor)| **in_actor && difference(a, b) > 0)
            .count();
        // Now put the same box behind the actor and down the sun ray.
        // Restrict to pixels inside the front face, clear of both a
        // silhouette and any shadow on the world below it.
        r.set_bodies(vec![BodyInstance {
            model: 0.,
            pos: [-4.6, -0.25, -0.55],
            com: [0.0625, 0.75, 0.75],
            rot: Quat::IDENTITY.to_array(),
            ..Default::default()
        }]);
        let clear = snap(&mut r, &gpu, &setup, Some(&unshadowed), "receiver-clear")?;
        let shaded = snap(&mut r, &gpu, &setup, Some(poses.frame()), "receiver-shaded")?;
        let receiver = clear
            .chunks_exact(4)
            .zip(shaded.chunks_exact(4))
            .zip(masks.last().unwrap())
            .enumerate()
            .filter(|(i, ((p, q), covered))| {
                let (u, v) = (i % 641, i / 641);
                !**covered
                    && (305..480).contains(&u)
                    && (150..315).contains(&v)
                    && difference(p, q) > 0
            })
            .count();
        eprintln!("shadowed body {receiver}");
        r.set_bodies(Vec::new());

        let grid = |offset: DVec3| ((at + offset) * 16.).as_i64vec3().to_array();
        scene.voxels()?.edit(|v| {
            v.fill(
                Shape::Box {
                    lo: grid(DVec3::new(1.5, 0., -2.)),
                    hi: grid(DVec3::new(2., 1., 2.)),
                },
                1,
            )
        });
        let other = world(&scene, &mut gpu, &mut r)?;
        terrain.destroy(&mut gpu);
        let wall = snap(&mut r, &gpu, &setup, None, "wall")?;
        let visible = snap(&mut r, &gpu, &setup, Some(poses.frame()), "over-wall")?;
        let upper = difference(&wall, &visible);
        let lower = difference(&wall[641 * 210 * 4..], &visible[641 * 210 * 4..]);
        eprintln!("above wall {upper}, below wall {lower}, through body {behind}");

        env.sun_dir = -Vec3::Y;
        r.inner.set_environment(env);
        let dark = snap(&mut r, &gpu, &setup, Some(poses.frame()), "dark")?;
        r.inner.set_local_lights(
            &mut gpu,
            &[PointLight {
                position: (at + DVec3::new(1., 1.65, 0.)).to_array(),
                color: [1., 0.2, 0.05],
                intensity: 35.,
                radius_m: 3.,
            }],
        )?;
        let lit = snap(&mut r, &gpu, &setup, Some(poses.frame()), "lit")?;
        // Count only pixels of the visible mesh, excluding the scene
        // behind it while the sky and terrain adapt to night.
        let changed = dark
            .chunks_exact(4)
            .zip(lit.chunks_exact(4))
            .zip(wall.chunks_exact(4).zip(visible.chunks_exact(4)))
            .take(641 * 180)
            .filter(|((a, b), (w, v))| difference(w, v) > 0 && difference(a, b) > 0)
            .count();
        eprintln!("local light changed {changed} character pixels above wall");
        r.set_meshes(&mut gpu, &[], 0)?;
        assert!(r.set_mesh_frame(poses.frame()).is_err());
        r.destroy(&mut gpu);
        other.destroy(&mut gpu);
        assert!(pixels > 6000 && motion > 1000 && residual < 300);
        assert!(ground > 1000 && ground_motion > 100 && on_mesh > 100);
        assert!(receiver > 500, "no mesh shadow on the voxel body");
        assert_eq!(behind, 0, "visible through a voxel body");
        assert!(upper > 2500 && upper < pixels - 1000 && lower < 100);
        assert!(changed > 1000);
    }
    let mismatch = masks[0]
        .iter()
        .zip(&masks[1])
        .filter(|(a, b)| a != b)
        .count();
    eprintln!("signed-site mask difference {mismatch}");
    assert!(mismatch < 100);
    Ok(())
}

#[test]
#[ignore = "requires Vulkan"]
fn a_mesh_between_a_lamp_and_terrain_body_or_mesh_casts_a_finite_shadow() -> Result<()> {
    use glam::Affine3A;
    use voxel_engine::mesh::{Batch, Geometry, Joint, Vertex};
    let mut gpu = Gpu::new(false)?;
    let file =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/scenes/courier/courier.scene.ron");
    // Keep absolute coordinates well outside the range where f32 can
    // represent a single voxel. Only the camera-relative palette is f32.
    for x in [-2_000_000., 2_000_000.] {
        let at = DVec3::new(x, 8., -x);
        let eye = at + DVec3::new(3.75, 1., 0.);
        let scene = Scene::read(
            &file,
            &Registry::core(),
            &Overrides {
                anchor: Some(eye.to_array()),
                ..Default::default()
            },
        )?;
        let mut r = HeadlessRenderer::new(&mut gpu, 641, 407)?;
        let mut env = scene.env();
        env.sun_dir = -Vec3::Y;
        env.haze = 0.;
        r.inner.set_environment(env);
        let terrain = world(&scene, &mut gpu, &mut r)?;
        r.inner.set_materials(&mut gpu, scene.materials())?;
        r.inner.set_local_lights(
            &mut gpu,
            &[PointLight {
                position: (at + DVec3::new(2.5, 3.5, 0.)).to_array(),
                color: [1., 0.45, 0.08],
                intensity: 75.,
                radius_m: 10.,
            }],
        )?;
        let setup = FrameSetup {
            camera: Camera {
                pos: eye,
                yaw: std::f32::consts::PI,
                pitch: 0.,
                fov_y: 38f32.to_radians(),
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
            clearance_vox: 12.,
            time_s: 0.,
        };
        let card = Geometry {
            vertices: [[0., -1., -1.], [0., 1., -1.], [0., 1., 1.], [0., -1., 1.]]
                .into_iter()
                .map(|position| Vertex {
                    position,
                    albedo: [0.25; 3],
                    joints: [0; 4],
                    weights: [1., 0., 0., 0.],
                })
                .collect(),
            indices: vec![0, 1, 2, 0, 2, 3],
            joints: 1,
        };
        r.set_meshes(&mut gpu, &[&card], 2)?;
        let dims = [2, 24, 24];
        r.set_body_models(&[(dims, &vec![1; 2 * 24 * 24])])?;
        let panel = |x: f32, y: f32, z, h, w| {
            Joint::from(Affine3A::from_scale_rotation_translation(
                Vec3::new(1., h, w),
                Quat::IDENTITY,
                Vec3::new(x - 3.75, y - 1., z),
            ))
        };
        // Count interior pixels in a narrow band of the actual receiver.
        // The caster is above this band, even when it crosses the screen.
        let darker = |a: &[u8], b: &[u8], rows: std::ops::Range<usize>| {
            a.chunks_exact(4)
                .zip(b.chunks_exact(4))
                .enumerate()
                .filter(|(i, (a, b))| {
                    rows.contains(&(i / 641))
                        && (285..356).contains(&(i % 641))
                        && a[0] > b[0].saturating_add(50)
                })
                .count()
        };
        for receiver in ["terrain", "voxel", "mesh"] {
            let mut f = Frame::default();
            if receiver == "mesh" {
                f.joints.push(panel(-0.75, 1., 0., 0.75, 0.75));
                f.batches.push(Batch {
                    mesh: 0,
                    first_joint: 0,
                    count: 1,
                });
            }
            r.set_bodies(if receiver == "voxel" {
                vec![BodyInstance {
                    model: 0.,
                    pos: [-4.5, 0., 0.],
                    com: [0.0625, 0.75, 0.75],
                    rot: Quat::IDENTITY.to_array(),
                    ..Default::default()
                }]
            } else {
                vec![]
            });
            let light = snap(&mut r, &gpu, &setup, Some(&f), &format!("{receiver}-clear"))?;
            let k = f.joints.len();
            f.joints.push(panel(1.25, 2.3, 0., 1., 0.22));
            f.batches.push(Batch {
                mesh: 0,
                first_joint: k as u32,
                count: 1,
            });
            let shadow = snap(
                &mut r,
                &gpu,
                &setup,
                Some(&f),
                &format!("{receiver}-blocked"),
            )?;
            f.joints[k] = panel(1.25, 2.3, 1.2, 1., 0.22);
            let aside = snap(&mut r, &gpu, &setup, Some(&f), &format!("{receiver}-moved"))?;
            f.joints[k] = panel(3., 3.95, 0., 1., 0.22);
            let far = snap(
                &mut r,
                &gpu,
                &setup,
                Some(&f),
                &format!("{receiver}-past-lamp"),
            )?;
            let rows = if receiver == "terrain" {
                327..378
            } else {
                178..229
            };
            let counts = [&shadow, &aside, &far].map(|image| darker(&light, image, rows.clone()));
            eprintln!("site {x} {receiver} point shadow [in front, moved, beyond] {counts:?}");
            assert!(
                counts[0] > 2000 && counts[1] < 40 && counts[2] < 40,
                "{receiver}: {counts:?}"
            );
        }
        r.destroy(&mut gpu);
        terrain.destroy(&mut gpu);
    }
    Ok(())
}

#[test]
#[ignore = "requires Vulkan"]
fn surfaces_one_voxel_apart_keep_their_depth_order_out_to_two_hundred_km() -> Result<()> {
    use glam::Affine3A;
    use voxel_engine::mesh::{Batch, Geometry, Joint, Vertex};
    let mut gpu = Gpu::new(false)?;
    // Test above the atmosphere. Rayleigh scattering otherwise makes
    // distant red and blue indistinguishable even with haze turned off.
    let eye = DVec3::new(-2_000_000., 128_000., 2_000_000.);
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/scenes/courier/courier.scene.ron");
    let scene = Scene::read(
        &path,
        &Registry::core(),
        &Overrides {
            anchor: Some(eye.to_array()),
            ..Default::default()
        },
    )?;
    let mut r = HeadlessRenderer::new(&mut gpu, 257, 151)?;
    let terrain = world(&scene, &mut gpu, &mut r)?;
    let mut env = scene.env();
    env.sun_dir = Vec3::new(-1., 1., 0.).normalize();
    env.haze = 0.;
    r.inner.set_environment(env);
    r.inner.set_materials(&mut gpu, scene.materials())?;
    let card = |albedo| Geometry {
        vertices: [[0., -1., -1.], [0., 1., -1.], [0., 1., 1.], [0., -1., 1.]]
            .into_iter()
            .map(|position| Vertex {
                position,
                albedo,
                joints: [0; 4],
                weights: [1., 0., 0., 0.],
            })
            .collect(),
        indices: vec![0, 1, 2, 0, 2, 3],
        joints: 1,
    };
    r.set_meshes(&mut gpu, &[&card([1., 0., 0.]), &card([0., 0., 1.])], 2)?;
    let setup = FrameSetup {
        camera: Camera {
            pos: eye,
            yaw: 0.,
            pitch: 0.,
            fov_y: 50f32.to_radians(),
        },
        lod_bias: 1.,
        debug: 0.,
        beam: false,
        checkerboard: false,
        quarter: false,
        eighth: false,
        sixteenth: false,
        temporal_start: true,
        eye_submerged: false,
        clearance_vox: 12.,
        time_s: 0.,
    };
    let mut comparisons = Vec::new();
    let center = |rgba: &[u8]| {
        let mut tile = Vec::new();
        for y in 66..85 {
            tile.extend_from_slice(&rgba[4 * (y * 257 + 119)..4 * (y * 257 + 138)]);
        }
        tile
    };
    for distance in [64., 4096., 200_000.] {
        // The distant walls subtend the same angle. Their separation
        // along the view axis is always one 6.25 cm voxel.
        let mut frame = Frame {
            joints: [distance, distance + 0.0625]
                .map(|x| {
                    Joint::from(Affine3A::from_scale_rotation_translation(
                        Vec3::splat(distance * 0.18),
                        Quat::IDENTITY,
                        Vec3::new(x, 0., 0.),
                    ))
                })
                .to_vec(),
            batches: vec![],
            shadow: None,
        };
        let mut pixels = Vec::new();
        for (i, order) in [vec![0], vec![1], vec![1, 0], vec![0, 1]]
            .into_iter()
            .enumerate()
        {
            frame.batches = order
                .into_iter()
                .map(|mesh| Batch {
                    mesh,
                    first_joint: mesh as u32,
                    count: 1,
                })
                .collect();
            let rgba = snap(
                &mut r,
                &gpu,
                &setup,
                Some(&frame),
                &format!("depth-{distance}-{i}"),
            )?;
            pixels.push(center(&rgba));
        }
        let counts = [1, 2, 3].map(|i| difference(&pixels[0], &pixels[i]));
        eprintln!("depth {distance} m, front vs back and both draw orders {counts:?}");
        comparisons.push((distance, counts));
    }

    // Exercise the late depth test and its consumer. Put dense gas
    // between 4 and 7 m. It must veil only the more distant card.
    use voxel_engine::gas::{GasPuff, GAS_GRID};
    let [nx, ny, nz] = GAS_GRID.map(|n| n as usize);
    let mut cells = vec![0; 4 * nx * ny * nz];
    let mut tints = cells.clone();
    for (row, colours) in cells.chunks_mut(nx * 4).zip(tints.chunks_mut(nx * 4)) {
        row[32 * 4..38 * 4].fill(255);
        for tint in colours.chunks_exact_mut(4) {
            tint.copy_from_slice(&[16, 255, 16, 255]);
        }
    }
    let puff = GasPuff {
        id: 0,
        version: 1,
        origin_m: (eye - DVec3::new(12., 10., 12.)).to_array(),
        cell_m: 0.5,
        lo: [32, 0, 0],
        hi: [38, GAS_GRID[1], GAS_GRID[2]],
        full: 8.,
        between: 1.,
        clock_s: 0.,
        drift: [0.; 3],
        cells: cells.into(),
        tints: tints.into(),
    };
    let mut veiled = Vec::new();
    for distance in [2., 9.] {
        let frame = Frame {
            joints: vec![Joint::from(Affine3A::from_scale_rotation_translation(
                Vec3::splat(distance * 0.18),
                Quat::IDENTITY,
                Vec3::new(distance, 0., 0.),
            ))],
            batches: vec![Batch {
                mesh: 0,
                first_joint: 0,
                count: 1,
            }],
            shadow: None,
        };
        r.set_gases(Vec::new());
        let dry = snap(
            &mut r,
            &gpu,
            &setup,
            Some(&frame),
            &format!("dry-{distance}"),
        )?;
        r.set_gases(vec![puff.clone()]);
        let gas = snap(
            &mut r,
            &gpu,
            &setup,
            Some(&frame),
            &format!("gas-{distance}"),
        )?;
        veiled.push(difference(&center(&dry), &center(&gas)));
    }
    r.destroy(&mut gpu);
    terrain.destroy(&mut gpu);
    for (distance, counts) in comparisons {
        assert_eq!(counts, [361, 0, 0], "incorrect occlusion at {distance} m");
    }
    eprintln!("card pixels veiled by gas [near, far] {veiled:?}");
    assert_eq!(veiled, [0, 361]);
    Ok(())
}
