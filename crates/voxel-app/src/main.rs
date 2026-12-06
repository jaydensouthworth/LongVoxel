//! LongVoxel test harness. Headless render → PNG, or interactive viewer.

mod viewer;

use anyhow::Result;
use ash::vk;
use glam::Vec3;
use gpu_allocator::MemoryLocation;
use voxel_engine::alpine::AlpineSource;
use voxel_engine::gpu::Gpu;
use voxel_engine::headless::{save_png, HeadlessRenderer};
use voxel_engine::types::Camera;
use voxel_engine::world::{build_world, BuildParams};
use voxel_engine::VOXEL_SIZE_M;

struct Args {
    width: u32,
    height: u32,
    out: std::path::PathBuf,
    frames: u32,
    pos: Option<Vec3>,
    yaw_deg: f32,
    pitch_deg: f32,
    depth: u32,
    seed: i32,
    lod_bias: f32,
    debug: f32,
    no_beam: bool,
    gen_bias: f32,
    view: bool,
    no_cb: bool,
    no_far: bool,
    fullscreen: bool,
    bench_secs: f32,
    yaw_sweep: bool,
    probe: bool,
}

fn parse_args() -> Args {
    let mut a = Args {
        width: 2560,
        height: 1440,
        out: "out.png".into(),
        frames: 1,
        pos: None,
        yaw_deg: 45.0,
        pitch_deg: -10.0,
        depth: 6,
        seed: 1337,
        lod_bias: 1.0,
        debug: 0.0,
        no_beam: false,
        gen_bias: 0.85,
        view: false,
        no_cb: false,
        no_far: false,
        fullscreen: false,
        bench_secs: 0.0,
        yaw_sweep: false,
        probe: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        let mut val = || it.next().expect("missing value for flag");
        match k.as_str() {
            "--width" => a.width = val().parse().unwrap(),
            "--height" => a.height = val().parse().unwrap(),
            "--out" => a.out = val().into(),
            "--frames" => a.frames = val().parse().unwrap(),
            "--pos" => {
                let v: Vec<f32> = val().split(',').map(|s| s.parse().unwrap()).collect();
                a.pos = Some(Vec3::new(v[0], v[1], v[2]));
            }
            "--yaw" => a.yaw_deg = val().parse().unwrap(),
            "--pitch" => a.pitch_deg = val().parse().unwrap(),
            "--depth" => a.depth = val().parse().unwrap(),
            "--seed" => a.seed = val().parse().unwrap(),
            "--lod-bias" => a.lod_bias = val().parse().unwrap(),
            "--debug" => a.debug = val().parse().unwrap(),
            "--no-beam" => a.no_beam = true,
            "--view" => a.view = true,
            "--no-cb" => a.no_cb = true,
            "--no-far" => a.no_far = true,
            "--fullscreen" => a.fullscreen = true,
            "--bench" => a.bench_secs = val().parse().unwrap(),
            "--yaw-sweep" => a.yaw_sweep = true,
            "--probe" => a.probe = true,
            "--gen-bias" => a.gen_bias = val().parse().unwrap(),
            other => panic!("unknown flag {other}"),
        }
    }
    a
}

fn main() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args = parse_args();

    let source = AlpineSource::new(args.seed as u64);
    let registry = voxel_engine::alpine::materials();
    let size_vox = 4i64.pow(args.depth);
    let world_m = size_vox as f32 * VOXEL_SIZE_M;

    if args.probe {
        // grid of ground height / forest density around world center,
        // for choosing camera and tour positions
        let c = world_m as f64 * 0.5;
        for dz in (-16..=16).step_by(2) {
            let mut row = String::new();
            for dx in (-16..=16).step_by(2) {
                let (x, z) = (c + dx as f64 * 250.0, c + dz as f64 * 250.0);
                let h = source.height_m(x, z, 0.5).0;
                let d = source.forest_density(x, z, h);
                row.push_str(&format!(
                    "{:5.0}/{:3.0} ",
                    h,
                    d * 100.0
                ));
            }
            log::info!("z{:+05}: {}", dz * 250, row);
        }
        return Ok(());
    }

    // camera: default to a spot above the terrain near center
    let fov_y = 60f32.to_radians();
    let pix_angle = 2.0 * (fov_y * 0.5).tan() / args.height as f32;
    let pos = args.pos.unwrap_or_else(|| {
        // spawn above the most forested spot near world center: the test
        // scene must start where the stress content is
        let c = world_m as f64 * 0.5;
        let mut best = (c, c, f64::MIN);
        for dz in -14..=14 {
            for dx in -14..=14 {
                let (x, z) = (c + dx as f64 * 220.0, c + dz as f64 * 220.0);
                let h = source.height_m(x, z, 2.0).0;
                let d = source.forest_density(x, z, h);
                let score = d * 3.0 - (h - 1350.0).abs() / 1500.0;
                if score > best.2 {
                    best = (x, z, score);
                }
            }
        }
        let y = source.height_m(best.0, best.1, 0.1).0 as f32 + 24.0;
        log::info!("auto spawn: {:.0},{:.0},{:.0}", best.0, y, best.1);
        Vec3::new(best.0 as f32, y, best.1 as f32)
    });

    let cache_key = format!(
        "alpine10n|seed={}|depth={}|gen={:.6}|pos={:.1},{:.1},{:.1}",
        args.seed, args.depth, pix_angle * args.gen_bias, pos.x, pos.y, pos.z
    );
    let cache_file = voxel_engine::cache::cache_path(&cache_key);
    let world = match voxel_engine::cache::load(&cache_file) {
        Ok(w) => {
            log::info!(
                "loaded cached world ({} nodes) from {}",
                w.nodes.len(),
                cache_file.display()
            );
            w
        }
        Err(_) => {
            let w = build_world(
                &source,
                &BuildParams {
                    depth: args.depth,
                    anchor_vox: [
                        (pos.x / VOXEL_SIZE_M) as f64,
                        (pos.y / VOXEL_SIZE_M) as f64,
                        (pos.z / VOXEL_SIZE_M) as f64,
                    ],
                    gen_angle: (pix_angle * args.gen_bias) as f64,
                },
                &registry,
            );
            if let Err(e) = voxel_engine::cache::save(&w, &cache_file) {
                log::warn!("world cache save failed: {e}");
            }
            w
        }
    };

    // far field: 1048 km of the same terrain at 16 m voxels, the near
    // world centered inside it; rays continue there when they leave the
    // near tree. Offset is exactly (1048576 - 65536)/2 m = 30720 far units.
    const FAR_VOXEL_M: f64 = 16.0;
    const FAR_DEPTH: u32 = 9;
    // center the near world inside the 1048.576 km far world
    let far_offset: f64 = (4_194_304.0 - world_m as f64) / 2.0 / FAR_VOXEL_M;
    let mut world = world;
    let far_root_idx = if args.no_far {
        None
    } else {
        let far_key = format!(
            "alpine10far|seed={}|gen={:.6}|pos={:.1},{:.1},{:.1}|off={:.0}",
            args.seed, pix_angle * args.gen_bias, pos.x, pos.y, pos.z, far_offset
        );
        let far_file = voxel_engine::cache::cache_path(&far_key);
        let far = match voxel_engine::cache::load(&far_file) {
            Ok(w) => {
                log::info!("loaded cached far world ({} nodes)", w.nodes.len());
                w
            }
            Err(_) => {
                let far_source =
                    AlpineSource::with_voxel_size(args.seed as u64, FAR_VOXEL_M)
                        .with_origin_offset(
                            -far_offset * FAR_VOXEL_M,
                            -far_offset * FAR_VOXEL_M,
                        )
                        ; // no carve: the handoff t strictly partitions space
                let w = build_world(
                    &far_source,
                    &BuildParams {
                        depth: FAR_DEPTH,
                        anchor_vox: [
                            pos.x as f64 / FAR_VOXEL_M + far_offset,
                            pos.y as f64 / FAR_VOXEL_M,
                            pos.z as f64 / FAR_VOXEL_M + far_offset,
                        ],
                        gen_angle: (pix_angle * args.gen_bias) as f64,
                    },
                &registry,
                );
                if let Err(e) = voxel_engine::cache::save(&w, &far_file) {
                    log::warn!("far world cache save failed: {e}");
                }
                w
            }
        };
        Some(voxel_engine::world::append_world(&mut world, &far))
    };
    let misc3 = match far_root_idx {
        Some(idx) => [
            f32::from_bits(idx),
            far_offset as f32,
            (FAR_VOXEL_M / voxel_engine::VOXEL_SIZE_M as f64) as f32,
            1.0,
        ],
        None => [0.0; 4],
    };

    let mut gpu = Gpu::new(args.view)?;

    // upload world
    let node_bytes: &[u8] = bytemuck::cast_slice(&world.nodes);
    let mat_bytes: &[u8] = bytemuck::cast_slice(&world.materials_packed);
    let normal_bytes: &[u8] = bytemuck::cast_slice(&world.normals_packed);
    let node_buf = gpu.create_buffer(
        "nodes",
        node_bytes.len() as u64,
        vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_DST,
        MemoryLocation::GpuOnly,
    )?;
    let mat_buf = gpu.create_buffer(
        "materials",
        mat_bytes.len() as u64,
        vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_DST,
        MemoryLocation::GpuOnly,
    )?;
    let normal_buf = gpu.create_buffer(
        "normals",
        normal_bytes.len() as u64,
        vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_DST,
        MemoryLocation::GpuOnly,
    )?;
    gpu.upload_to_buffer(&node_buf, 0, node_bytes)?;
    gpu.upload_to_buffer(&mat_buf, 0, mat_bytes)?;
    gpu.upload_to_buffer(&normal_buf, 0, normal_bytes)?;

    if args.view {
        return viewer::run(
            gpu,
            node_buf,
            mat_buf,
            normal_buf,
            viewer::ViewerConfig {
                width: args.width,
                height: args.height,
                lod_bias: args.lod_bias,
                debug: args.debug,
                beam: !args.no_beam,
                checkerboard: !args.no_cb,
                fullscreen: args.fullscreen,
                bench_secs: args.bench_secs,
                root_size_vox: world.root_size_vox as u32,
                materials: registry,
                misc3,
                spawn: pos,
                yaw: args.yaw_deg.to_radians(),
                pitch: args.pitch_deg.to_radians(),
            },
        );
    }

    let mut renderer = HeadlessRenderer::new(
        &mut gpu,
        args.width,
        args.height,
        voxel_engine::shaders::TRACE,
        voxel_engine::shaders::BEAM,
    )?;
    renderer.bind_world(&gpu, &node_buf, &mat_buf, &normal_buf);
    renderer.set_materials(&mut gpu, &registry)?;

    let cam = Camera {
        pos,
        yaw: args.yaw_deg.to_radians(),
        pitch: args.pitch_deg.to_radians(),
        fov_y,
    };
    log::info!("camera at {pos:?}, world {world_m:.0} m");

    let beam_grid = if args.no_beam {
        [0.0, 0.0, 0.0, 0.0]
    } else {
        [
            renderer.beam_grid().0 as f32,
            renderer.beam_grid().1 as f32,
            0.0,
            0.0,
        ]
    };
    if args.yaw_sweep {
        for yaw_deg in (0..360).step_by(45) {
            let cam2 = Camera {
                yaw: (yaw_deg as f32).to_radians(),
                ..cam
            };
            let mut ts = Vec::new();
            for i in 0..8 {
                let push = cam2.push(
                    args.width,
                    args.height,
                    [
                        i as f32,
                        world.root_size_vox as f32,
                        args.lod_bias,
                        args.debug,
                    ],
                    beam_grid,
                    misc3,
                );
                let (_, gpu_ms, _) = renderer.render(&gpu, &push)?;
                ts.push(gpu_ms);
            }
            ts.sort_by(|a, b| a.partial_cmp(b).unwrap());
            log::info!("yaw {:3}: median {:.3} ms", yaw_deg, ts[ts.len() / 2]);
        }
        renderer.destroy(&mut gpu);
        gpu.destroy_buffer(node_buf);
        gpu.destroy_buffer(mat_buf);
        gpu.destroy_buffer(normal_buf);
        return Ok(());
    }

    let mut times = Vec::with_capacity(args.frames as usize);
    let mut beam_times = Vec::with_capacity(args.frames as usize);
    let mut pixels = Vec::new();
    for i in 0..args.frames {
        let push = cam.push(
            args.width,
            args.height,
            [
                i as f32,
                world.root_size_vox as f32,
                args.lod_bias,
                args.debug,
            ],
            beam_grid,
            misc3,
        );
        let (px, gpu_ms, beam_ms) = renderer.render(&gpu, &push)?;
        times.push(gpu_ms);
        beam_times.push(beam_ms);
        pixels = px;
    }

    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    beam_times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let median = times[times.len() / 2];
    let worst = *times.last().unwrap();
    log::info!(
        "{} frame(s) @ {}x{}: median {:.3} ms (beam {:.3}), worst {:.3} ms ({:.0} / {:.0} fps)",
        args.frames, args.width, args.height, median,
        beam_times[beam_times.len() / 2], worst,
        1000.0 / median, 1000.0 / worst
    );

    save_png(&args.out, args.width, args.height, &pixels)?;
    log::info!("wrote {}", args.out.display());

    gpu.destroy_buffer(node_buf);
    gpu.destroy_buffer(mat_buf);
    gpu.destroy_buffer(normal_buf);
    renderer.destroy(&mut gpu);
    Ok(())
}
