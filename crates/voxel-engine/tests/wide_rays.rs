//! Exercise pixel, tile and optical boundaries during ray traversal.
use anyhow::Result;
use glam::DVec3;
use voxel_engine::{
    atmosphere::Environment,
    effects::{Effects, Wind},
    gpu::Gpu,
    gpu_world::GpuWorld,
    headless::HeadlessRenderer,
    material::{Material, MaterialRegistry},
    renderer::WorldInfo,
    source::{RegionClass, VoxelSource},
    types::{Camera, FrameSetup},
    world::{append_world, build_world, BuildParams, World},
};

struct RedGround;
impl VoxelSource for RedGround {
    fn classify(&self, _: [i64; 3], _: i64) -> RegionClass {
        RegionClass::Solid(1)
    }
    fn sample_block(&self, _: [i64; 3], _: i64, mats: &mut [u8; 64], _: &mut [f32; 3]) -> u64 {
        mats.fill(1);
        u64::MAX
    }
}

#[test]
#[ignore = "requires a Vulkan device with an ultrawide image and a 160 MiB storage range"]
fn full_rate_and_sparse_rays_reach_the_last_tile_without_wrapping() -> Result<()> {
    const WIDTH: u32 = 4225;
    const HEIGHT: u32 = 1025;
    with_red_ground(WIDTH, HEIGHT, |gpu, view, mut frame| {
        for sparse in [false, true] {
            frame.checkerboard = sparse;
            frame.quarter = sparse;
            view.inner.discard_camera_history();
            for _ in 0..if sparse { 6 } else { 2 } {
                view.render(gpu, &frame)?;
            }
            let rgba = view.read_pixels(gpu)?;
            // The entire frustum hits the same red material. Include pixels
            // across both tile edges and the odd last row and column.
            for y in [0, 31, 32, 511, 992, 1023, 1024] {
                for x in [0, 1, 31, 1024, 2080, 4095, 4096, 4159, 4223, 4224] {
                    let p = (y * WIDTH + x) as usize * 4;
                    let c = &rgba[p..p + 3];
                    anyhow::ensure!(
                        c[0] > 120
                            && c[0] > c[1].saturating_add(50)
                            && c[0] > c[2].saturating_add(50),
                        "sparse={sparse}, ({x},{y}) outside red surface: {c:?}"
                    );
                }
            }
        }
        Ok(())
    })
}

#[test]
#[ignore = "requires Vulkan"]
fn sparse_startup_with_more_holes_than_half_the_image() -> Result<()> {
    // The first sixteenth-rate frame must guess 15 of every 16 pixels.
    // Frame two shades every missing ray, including the tail of the queue.
    for (w, h) in [(513, 289), (137, 263), (4, 5), (1, 9)] {
        with_red_ground(w, h, |gpu, view, mut frame| {
            frame.checkerboard = true;
            frame.quarter = true;
            frame.eighth = true;
            frame.sixteenth = true;
            for phase in 1..=3 {
                view.render(gpu, &frame)?;
                let rgba = view.read_pixels(gpu)?;
                let bad = rgba
                    .chunks_exact(4)
                    .filter(|c| {
                        c[0] <= 120
                            || c[0] <= c[1].saturating_add(50)
                            || c[0] <= c[2].saturating_add(50)
                    })
                    .count();
                anyhow::ensure!(bad == 0, "{w}x{h} phase {phase} lost {bad} red pixels");
            }
            Ok(())
        })?;
    }
    Ok(())
}

fn with_red_ground(
    w: u32,
    h: u32,
    exercise: impl FnOnce(&mut Gpu, &mut HeadlessRenderer, FrameSetup) -> Result<()>,
) -> Result<()> {
    let mut materials = MaterialRegistry::new();
    materials.set(1, "red", Material::hard([0.9, 0.03, 0.01], 0., 0.));
    with_world(w, h, &RedGround, &materials, exercise)
}

fn with_world(
    w: u32,
    h: u32,
    source: &dyn VoxelSource,
    materials: &MaterialRegistry,
    exercise: impl FnOnce(&mut Gpu, &mut HeadlessRenderer, FrameSetup) -> Result<()>,
) -> Result<()> {
    let world = build_world(
        source,
        &BuildParams {
            depth: 4,
            anchor_vox: [128., 272., 128.],
            gen_angle: 0.,
            prefabs: None,
        },
        materials,
    );
    let info = WorldInfo {
        root_size_vox: world.root_size_vox as f32,
        near_top_vox: world.top_vox() as f32,
        ..WorldInfo::default()
    };
    with_trees(w, h, &world, info, materials, exercise)
}

fn with_trees(
    w: u32,
    h: u32,
    world: &World,
    info: WorldInfo,
    materials: &MaterialRegistry,
    exercise: impl FnOnce(&mut Gpu, &mut HeadlessRenderer, FrameSetup) -> Result<()>,
) -> Result<()> {
    let mut gpu = Gpu::new(false)?;
    let buffers = GpuWorld::new(&mut gpu, world, 1, 4)?;
    let mut view = HeadlessRenderer::new(&mut gpu, w, h)?;
    view.inner
        .bind_world(&gpu, &buffers.nodes, &buffers.mats, &buffers.normals, info);
    let result = (|| -> Result<()> {
        view.inner.set_materials(&mut gpu, materials)?;
        view.inner.set_environment(Environment::default());
        view.set_effects(&mut gpu, Default::default())?;
        let frame = FrameSetup {
            camera: Camera {
                pos: DVec3::new(8., 17., 8.),
                yaw: 0.,
                pitch: -1.5,
                fov_y: 0.6,
            },
            lod_bias: 1.,
            debug: 8.,
            beam: false,
            checkerboard: false,
            quarter: false,
            eighth: false,
            sixteenth: false,
            temporal_start: false,
            eye_submerged: false,
            clearance_vox: 0.,
            time_s: 0.,
        };
        exercise(&mut gpu, &mut view, frame)
    })();
    view.destroy(&mut gpu);
    buffers.destroy(&mut gpu);
    result
}

// A long line of sight under a one-voxel ledge. The old iteration
// limit lost the back wall in the middle of this image. Off to the
// sides the ray can skip the open interval in front of the wall.
#[test]
#[ignore = "requires Vulkan"]
fn a_grazing_far_ray_finishes_under_a_ledge_and_across_empty_columns() -> Result<()> {
    struct Ledge;
    impl VoxelSource for Ledge {
        fn classify(&self, [x, y, z]: [i64; 3], s: i64) -> RegionClass {
            let ledge = y <= 8193 && y + s > 8193 && z < 8196 && z + s > 8188;
            let wall =
                x < 12292 && x + s > 12288 && y < 8256 && y + s > 8128 && z < 8256 && z + s > 8128;
            if ledge || wall {
                RegionClass::Mixed
            } else {
                RegionClass::Empty
            }
        }
        fn sample_block(
            &self,
            p: [i64; 3],
            d: i64,
            mats: &mut [u8; 64],
            normal: &mut [f32; 3],
        ) -> u64 {
            let mut mask = 0;
            for i in 0..64 {
                let at = std::array::from_fn(|a| p[a] + d * ((i >> (2 * a)) & 3));
                if self.classify(at, d) != RegionClass::Empty {
                    mask |= 1 << i;
                }
            }
            mats.fill(1);
            *normal = [-1., 0., 0.];
            mask
        }
    }
    let mut materials = MaterialRegistry::new();
    materials.set(1, "red", Material::hard([0.9, 0.03, 0.01], 0., 0.));
    let params = BuildParams {
        depth: 4,
        anchor_vox: [128., 272., 128.],
        gen_angle: 0.,
        prefabs: None,
    };
    let mut near = build_world(&RedGround, &params, &materials);
    let far = build_world(&Ledge, &BuildParams { depth: 7, ..params }, &materials);
    let top = near.top_vox();
    let far_root = append_world(&mut near, &far);
    let info = WorldInfo {
        root_size_vox: near.root_size_vox as f32,
        near_top_vox: top as f32,
        far: [f32::from_bits(far_root), 0., 16., 1.],
        far_origin: [56., 8175.5, 8184.],
        far_top: far.top_vox() as f32,
        far_size: far.root_size_vox as f32,
        ..WorldInfo::default()
    };
    // Odd dimensions also exercise a partial workgroup in both axes.
    const W: usize = 513;
    with_trees(
        W as u32,
        W as u32,
        &near,
        info,
        &materials,
        |gpu, view, mut frame| {
            frame.camera.pitch = 0.;
            frame.camera.fov_y = 0.004;
            frame.debug = 0.;
            frame.temporal_start = true;
            for i in 0..8 {
                let step = i as f64 * 0.125;
                frame.camera.pos.x = 8. + step;
                view.render(gpu, &frame)?;
                if i == 0 || i == 7 {
                    let depths = view.read_world_depth(gpu)?;
                    for (x, &depth) in depths[(W / 2) * W..(W / 2 + 1) * W].iter().enumerate() {
                        let expected = 12288. - 64. - step as f32;
                        assert!(
                            (depth - expected).abs() < 0.1,
                            "frame {i}, x {x}, depth {depth}"
                        );
                    }
                }
            }
            Ok(())
        },
    )
}

#[test]
#[ignore = "requires Vulkan with room for a 3840x1024 frame"]
fn native_resize_preserves_world_and_bindings_across_dispatch_sizes() -> Result<()> {
    // Keep the headless wrapper's own readback and overlay images at the
    // largest size. Each render waits for completion before the next resize.
    with_red_ground(3840, 1024, |gpu, view, mut frame| {
        let sets = [0, 1].map(|i| view.inner.frame_set(i));
        let layout = view.inner.set_layout();
        let corners = view.inner.corners();
        view.render(gpu, &frame)?;
        frame.checkerboard = true;
        frame.quarter = true;
        frame.eighth = true;
        frame.sixteenth = true;
        frame.temporal_start = true;
        for (w, h, replaced) in [
            (513, 289, true),    // Give back the large backing images.
            (517, 291, true),    // Grow into the next allocation.
            (518, 291, false),   // Use its spare pixels.
            (3839, 1023, true),  // 120 x 32 tiles, first split dispatch.
            (3807, 1023, false), // 119 x 32 tiles, compact dispatch.
            (3840, 1024, false),
        ] {
            let parity = view.inner.next_parity();
            let before = view.inner.output().raw;
            assert_eq!(view.inner.resize(gpu, w, h)?, replaced);
            assert_eq!(view.inner.output().raw != before, replaced);
            assert_eq!((view.inner.width, view.inner.height), (w, h));
            assert_eq!(view.inner.next_parity(), parity);
            assert_eq!(view.inner.corners(), corners);
            assert_eq!(view.inner.set_layout(), layout);
            assert_eq!([0, 1].map(|i| view.inner.frame_set(i)), sets);
            // A changed rectangle must seed every pixel on its first
            // frame. A stable one must resume sparse sampling.
            view.render(gpu, &frame)?;
            assert_eq!(view.inner.last_trace_mode(), Some(0));
            assert!(!view.inner.resize(gpu, w, h)?);
            let valid = view.inner.output().raw;
            for (bad_w, bad_h) in [(0, h), (w, u32::MAX)] {
                assert!(view.inner.resize(gpu, bad_w, bad_h).is_err());
                assert_eq!((view.inner.width, view.inner.height), (w, h));
                assert_eq!(view.inner.output().raw, valid);
            }
            view.render(gpu, &frame)?;
            assert_eq!(view.inner.last_trace_mode(), Some(4));
            let rgba = view.read_pixels(gpu)?;
            let depth = view.read_world_depth(gpu)?;
            assert_eq!(depth.len(), (w * h) as usize);
            assert_eq!(rgba.len(), depth.len() * 4);
            for (x, y) in [
                (0, 0),
                (w / 2, h / 2),
                (w - 1, 0),
                (0, h - 1),
                (w - 1, h - 1),
            ] {
                let i = (y * w + x) as usize;
                let c = &rgba[i * 4..i * 4 + 3];
                anyhow::ensure!(
                    c[0] > 120
                        && c[0] > c[1].saturating_add(50)
                        && c[0] > c[2].saturating_add(50)
                        && (0.9..2.1).contains(&depth[i]),
                    "{w}x{h} lost terrain at ({x},{y}), color {c:?}, depth {}",
                    depth[i]
                );
            }
        }
        Ok(())
    })
}

#[test]
#[ignore = "requires Vulkan"]
fn moving_viewport_matches_a_dedicated_target_including_the_last_row_and_column() -> Result<()> {
    // The first resize preserves the aspect ratio. It still has to forget
    // every old depth, colour, sparse tile and recovery ray. A bright sky
    // outside the new rectangle exposes filter taps into unused space.
    let (w, h) = (259, 147);
    let render = |cap_w, cap_h| -> Result<Vec<(Vec<u8>, Vec<f32>)>> {
        let mut results = Vec::new();
        with_red_ground(cap_w, cap_h, |gpu, view, mut frame| {
            frame.debug = 0.;
            frame.temporal_start = true;
            frame.camera.pitch = 1.2;
            for _ in 0..4 {
                view.render(gpu, &frame)?;
            }
            if (cap_w, cap_h) == (w, h) {
                view.inner.discard_camera_history();
            }
            for i in 0..56 {
                view.inner.fit_viewport(w, h);
                assert_eq!((view.inner.width, view.inner.height), (w, h));
                frame.checkerboard = true;
                frame.quarter = i < 33;
                frame.eighth = i < 26;
                frame.sixteenth = i < 22;
                frame.camera.pitch = -0.105 + (i as f32 * 0.31).sin() * 0.12;
                frame.camera.yaw = 0.37 + i as f32 * 0.016;
                view.render(gpu, &frame)?;
                if [0, 1, 3, 16, 21, 25, 32, 39, 55].contains(&i) {
                    let color = view.read_pixels(gpu)?;
                    let depth = view.read_world_depth(gpu)?;
                    assert_eq!(depth.len(), (w * h) as usize);
                    assert_eq!(color.len(), 4 * depth.len());
                    results.push((color, depth));
                }
            }
            // Grow past the original limits. Projection uses the requested
            // shape but all writes, dispatches and copies stay in bounds.
            view.inner.fit_viewport(8192, 4096);
            frame.camera.pitch = -1.45;
            view.render(gpu, &frame)?;
            assert_eq!((view.inner.width, view.inner.height), (cap_w, cap_h));
            let depth = view.read_world_depth(gpu)?;
            assert_eq!(depth.len(), (cap_w * cap_h) as usize);
            anyhow::ensure!(
                depth.iter().all(|d| (0.9..1.6).contains(d)),
                "resize introduced stale or missing terrain"
            );
            Ok(())
        })?;
        Ok(results)
    };
    let dedicated = render(w, h)?;
    let cropped = render(2 * w, 2 * h)?;
    for (index, ((a, da), (b, db))) in dedicated.iter().zip(&cropped).enumerate() {
        let changed = da.iter().zip(db).filter(|(a, b)| a != b).count();
        anyhow::ensure!(
            changed == 0,
            "{changed} depth differences on sample {index}"
        );
        let error = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        anyhow::ensure!(
            error <= 1,
            "maximum channel error {error} on sample {index}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires Vulkan"]
fn reflection_and_wind_leave_recovery_rays_intact_in_a_smaller_viewport() -> Result<()> {
    // Mirror requests grow from both ends of a buffer shared with the
    // pattern rays. The high end depends on the allocation, not the view.
    // A full mirror beside wind-driven grass exercises both trace pipelines
    // while the sparse start needs almost a whole image of recovery rays.
    struct Shore;
    impl VoxelSource for Shore {
        fn classify(&self, o: [i64; 3], size: i64) -> RegionClass {
            if o[0] >= 128 {
                RegionClass::Solid(2)
            } else if o[0] + size <= 128 {
                RegionClass::Solid(1)
            } else {
                RegionClass::Mixed
            }
        }
        fn sample_block(&self, o: [i64; 3], _: i64, m: &mut [u8; 64], _: &mut [f32; 3]) -> u64 {
            m.fill(if o[0] < 128 { 1 } else { 2 });
            u64::MAX
        }
    }
    let mut materials = MaterialRegistry::new();
    materials.set(1, "pool", Material::clear([0.02, 0.09, 0.4], [5.; 3], 0.8));
    materials.set(
        2,
        "grass",
        Material::foliage([0.06, 0.75, 0.02], 0., 0.).swaying(),
    );
    let render = |cw, ch| -> Result<Vec<f32>> {
        let mut depths = Vec::new();
        with_world(cw, ch, &Shore, &materials, |gpu, view, mut frame| {
            view.set_effects(
                gpu,
                Effects {
                    wind: Some(Wind {
                        direction: [1., 0.],
                        strength: 0.75,
                        gust_m: 2.,
                        speed_m_s: 1.,
                        reach_m: 6.,
                    }),
                    ..Effects::default()
                },
            )?;
            view.inner.fit_viewport(259, 147);
            frame.debug = 0.;
            frame.checkerboard = true;
            frame.quarter = true;
            frame.eighth = true;
            frame.sixteenth = true;
            for i in 0..10 {
                frame.time_s = 0.02 * i as f64;
                frame.camera.pos.x += 0.006;
                view.render(gpu, &frame)?;
                let depth = view.read_world_depth(gpu)?;
                anyhow::ensure!(
                    depth.iter().all(|d| (0.9..1.6).contains(d)),
                    "lost a surface at frame {i} with allocation {cw}x{ch}"
                );
                depths.extend(depth);
            }
            Ok(())
        })?;
        Ok(depths)
    };
    let dedicated = render(259, 147)?;
    let cropped = render(777, 441)?;
    let changed = dedicated
        .iter()
        .zip(&cropped)
        .filter(|(a, b)| a != b)
        .count();
    anyhow::ensure!(changed == 0, "{changed} depth differences");
    Ok(())
}

#[test]
#[ignore = "requires Vulkan"]
fn clear_surface_survives_averaged_and_collapsed_cells() -> Result<()> {
    // A red bed under a blue medium. Across x=128 the layer goes
    // from one homogeneous 4³ cell deep to a single row in a mixed
    // leaf. The low albedo byte of blue encodes the *red* material id.
    struct Shelf;
    impl VoxelSource for Shelf {
        fn classify(&self, o: [i64; 3], size: i64) -> RegionClass {
            if o[1] >= 192 {
                RegionClass::Empty
            } else if o[1] + size <= 188 {
                RegionClass::Solid(1)
            } else {
                RegionClass::Mixed
            }
        }
        fn sample_block(&self, o: [i64; 3], d: i64, mats: &mut [u8; 64], _: &mut [f32; 3]) -> u64 {
            assert_eq!(d, 1);
            if o[1] >= 192 {
                return 0;
            }
            let bottom = if o[0] < 128 { 188 } else { 191 };
            for (i, m) in mats.iter_mut().enumerate() {
                *m = if o[1] + ((i >> 2) & 3) as i64 >= bottom { 2 } else { 1 };
            }
            u64::MAX
        }
    }

    let mut materials = MaterialRegistry::new();
    materials.set(1, "bed", Material::hard([0.8, 0.01, 0.01], 0., 0.));
    materials.set(2, "blue", Material::clear([1. / 65025., 0.12, 0.9], [48.; 3], 0.02));
    with_world(128, 96, &Shelf, &materials, |gpu, view, mut frame| {
        frame.debug = 0.;
        // Same view, with footprints of ~0.5, ~2.5 and ~5 voxels.
        for bias in [1., 5., 10.] {
            frame.lod_bias = bias;
            view.inner.discard_camera_history();
            for _ in 0..4 {
                view.render(gpu, &frame)?;
            }
            let rgba = view.read_pixels(gpu)?;
            for y in [24, 72] {
                let i = 4 * (y * 128 + 64);
                let pixel = &rgba[i..i + 3];
                assert!(pixel[2] > pixel[0], "lost blue surface at {y}, bias {bias}: {pixel:?}");
            }
        }
        Ok(())
    })
}

// The visible sides of a 45 degree wall alternate -X and -Z. A low
// sun passes along the wall. Both sides should sample the sky outside
// the same plane. Sampling the two cube hemispheres leaves dark bars.
#[test]
#[ignore = "requires Vulkan"]
fn an_oblique_wall_keeps_daylight_across_voxel_steps() -> Result<()> {
    struct Wall;
    impl VoxelSource for Wall {
        fn classify(&self, o: [i64; 3], size: i64) -> RegionClass {
            let front = o[0] + o[2];
            if front + 2 * size <= 256 || front >= 264 {
                RegionClass::Empty
            } else {
                RegionClass::Mixed
            }
        }
        fn sample_block(
            &self,
            o: [i64; 3],
            d: i64,
            mats: &mut [u8; 64],
            axis: &mut [f32; 3],
        ) -> u64 {
            assert_eq!(d, 1);
            *axis = glam::Vec3::new(-1., 0., -1.).normalize().to_array();
            mats.fill(1);
            let mut mask = 0;
            for i in 0..64 {
                let xz = o[0] + o[2] + (i & 3) + (i >> 4);
                if (256..264).contains(&xz) {
                    mask |= 1u64 << i;
                }
            }
            mask
        }
    }
    let mut materials = MaterialRegistry::new();
    materials.set(1, "wall", Material::planar([0.54, 0.49, 0.44], 0., 0.));
    with_world(320, 160, &Wall, &materials, |gpu, view, mut frame| {
        view.inner.set_environment(Environment {
            sun_dir: glam::Vec3::new(-1., 0.31, 0.65).normalize(),
            ..Environment::default()
        });
        frame.debug = 0.;
        frame.camera = Camera {
            pos: DVec3::new(5.4, 8., 5.4),
            yaw: std::f32::consts::FRAC_PI_4,
            pitch: 0.,
            fov_y: 0.6,
        };
        for _ in 0..48 {
            view.render(gpu, &frame)?;
        }
        let pixels = view.read_pixels(gpu)?;
        let mut values: Vec<_> = (48..272)
            .map(|x| {
                (28..132)
                    .map(|y| pixels[4 * (y * 320 + x) + 1] as u32)
                    .sum::<u32>()
                    / 104
            })
            .collect();
        values.sort_unstable();
        let lo = values[22];
        let hi = values[201];
        eprintln!("wall = {lo} .. {hi}");
        anyhow::ensure!(
            lo > 70 && hi - lo < 12,
            "striped wall, columns span {lo}..{hi}"
        );
        Ok(())
    })
}

// Look squarely at the lower edge of a projecting course. Its silhouette
// in the vertical section is a straight line, even where the camera sees
// both risers and treads of the underlying 3D grid.
#[test]
#[ignore = "requires Vulkan"]
fn a_cornice_on_an_oblique_wall_is_one_course() -> Result<()> {
    use voxel_engine::source::WallGrid;
    struct Course {
        axis: glam::Vec2,
        grid: WallGrid,
    }
    impl VoxelSource for Course {
        fn classify(&self, _: [i64; 3], _: i64) -> RegionClass {
            RegionClass::Mixed
        }

        fn sample_block(
            &self,
            o: [i64; 3],
            d: i64,
            mats: &mut [u8; 64],
            normal: &mut [f32; 3],
        ) -> u64 {
            assert_eq!(d, 1);
            *normal = [self.axis.x, 0., self.axis.y];
            let mut mask = 0;
            for i in 0..64 {
                let cell = [o[0] + (i & 3), o[2] + (i >> 4)];
                let d = self.grid.project(cell.map(|a| a as f64 + 0.5 - 128.), cell);
                let ledge = o[1] + ((i >> 2) & 3) >= 128;
                if d >= -8. && d <= if ledge { 2.3 } else { 0. } {
                    mask |= 1u64 << i;
                    mats[i as usize] = if ledge { 1 } else { 2 };
                }
            }
            mask
        }
    }
    let mut materials = MaterialRegistry::new();
    for (i, name, colour) in [
        (1, "cap", [0.9, 0.05, 0.05]),
        (2, "wall", [0.04, 0.12, 0.7]),
    ] {
        let mut mat = Material::planar(colour, 0., 0.).finished(0.8, 0.04);
        mat.contour = true;
        materials.try_set(i, name, mat)?;
    }
    let axis = glam::Vec2::new(-1., 0.57).normalize();
    let course = Course {
        axis,
        grid: WallGrid::new(axis.to_array()),
    };
    with_world(384, 192, &course, &materials, |gpu, view, mut frame| {
        let [x, z] = axis.to_array().map(f64::from);
        frame.camera = Camera {
            pos: DVec3::new(128. + x * 42., 111., 128. + z * 42.) / 16.,
            yaw: (-axis.y).atan2(-axis.x),
            pitch: 0.41,
            fov_y: 0.55,
        };
        for quarter in [false, true] {
            frame.quarter = quarter;
            frame.temporal_start = quarter;
            for _ in 0..24 {
                view.render(gpu, &frame)?;
            }
            let pixels = view.read_pixels(gpu)?;
            let heights: Vec<_> = (24..360)
                .map(|x| {
                    (0..192)
                        .filter(|y| {
                            let i = 4 * (y * 384 + x);
                            pixels[i] > pixels[i + 2]
                        })
                        .count()
                })
                .collect();
            let (lo, hi) = (
                *heights.iter().min().unwrap(),
                *heights.iter().max().unwrap(),
            );
            eprintln!("course (quarter {quarter}) = {lo}..{hi}");
            anyhow::ensure!(
                lo > 68 && hi < 124 && hi - lo <= 2,
                "broken course at {lo}..{hi}"
            );
        }
        Ok(())
    })
}
