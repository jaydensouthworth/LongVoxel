//! LongVoxel test harness. Headless render → PNG, or interactive viewer.

mod viewer;

use anyhow::Result;
use ash::vk;
use glam::Vec3;
use gpu_allocator::MemoryLocation;
use voxel_engine::alpine::AlpineSource;
use voxel_engine::atmosphere::Environment;
use voxel_engine::gpu::Gpu;
use voxel_engine::headless::{save_png, HeadlessRenderer};
use voxel_engine::material::MaterialRegistry;
use voxel_engine::renderer::{PassTimes, WorldInfo};
use voxel_engine::source::VoxelSource;
use voxel_engine::types::{Camera, FrameSetup};
use voxel_engine::world::{build_world, BuildParams, World};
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
    sun_az: f32,
    sun_el: f32,
    haze: Option<f32>,
    exposure: f32,
    light_budget: u32,
    no_ts: bool,
    path: Option<String>,
    flicker: u32,
}

fn parse_args() -> Args {
    let mut a = Args {
        width: 2560,
        height: 1440,
        out: "out.png".into(),
        frames: 48,
        pos: None,
        yaw_deg: 180.0,
        pitch_deg: -6.0,
        depth: 10,
        seed: 1337,
        lod_bias: 1.0,
        debug: 0.0,
        no_beam: true,
        gen_bias: 1.0,
        view: false,
        no_cb: false,
        no_far: false,
        fullscreen: false,
        bench_secs: 0.0,
        yaw_sweep: false,
        probe: false,
        sun_az: 125.0,
        sun_el: 34.0,
        haze: None,
        exposure: 1.0,
        light_budget: 1 << 17,
        no_ts: false,
        path: None,
        flicker: 0,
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
            "--beam" => a.no_beam = false,
            "--no-beam" => a.no_beam = true,
            "--view" => a.view = true,
            "--no-cb" => a.no_cb = true,
            "--no-far" => a.no_far = true,
            "--fullscreen" => a.fullscreen = true,
            "--bench" => a.bench_secs = val().parse().unwrap(),
            "--yaw-sweep" => a.yaw_sweep = true,
            "--probe" => a.probe = true,
            "--gen-bias" => a.gen_bias = val().parse().unwrap(),
            "--sun-az" => a.sun_az = val().parse().unwrap(),
            "--sun-el" => a.sun_el = val().parse().unwrap(),
            "--haze" => a.haze = Some(val().parse().unwrap()),
            "--exposure" => a.exposure = val().parse().unwrap(),
            "--light-budget" => a.light_budget = val().parse().unwrap(),
            "--no-ts" => a.no_ts = true,
            "--path" => a.path = Some(val()),
            "--flicker" => a.flicker = val().parse().unwrap(),
            other => panic!("unknown flag {other}"),
        }
    }
    a
}

/// Load a world from the disk cache, or build and cache it.
fn cached_world(
    key: &str,
    what: &str,
    source: &dyn VoxelSource,
    params: &BuildParams,
    registry: &MaterialRegistry,
) -> World {
    let file = voxel_engine::cache::cache_path(key);
    match voxel_engine::cache::load(&file) {
        Ok(w) => {
            log::info!("loaded cached {what} world ({} nodes)", w.nodes.len());
            w
        }
        Err(_) => {
            log::info!("generating {what} world...");
            let w = build_world(source, params, registry);
            if let Err(e) = voxel_engine::cache::save(&w, &file) {
                log::warn!("{what} world cache save failed: {e}");
            }
            w
        }
    }
}

/// Empty distance around the camera, in voxels (near tree).
fn clearance(world: &World, cam: &Camera) -> f32 {
    let p = cam.pos / VOXEL_SIZE_M;
    world.clearance_vox([p.x as f64, p.y as f64, p.z as f64])
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

/// Steady-state pass times: per-pass medians over the back half of a run
/// (the front half is the lighting cache filling).
fn steady(times: &[PassTimes]) -> PassTimes {
    let tail = &times[times.len() / 2..];
    let m = |f: fn(&PassTimes) -> f64| median(&mut tail.iter().map(f).collect::<Vec<_>>());
    PassTimes {
        pyramid: m(|t| t.pyramid),
        beam: m(|t| t.beam),
        schedule: m(|t| t.schedule),
        trace: m(|t| t.trace),
        light: m(|t| t.light),
        shade: m(|t| t.shade),
        resolve: m(|t| t.resolve),
    }
}

/// Compare two PNGs of the same size; logs how far apart they are.
/// Returns true when every channel of every pixel is within `tolerance`.
fn diff_images(a: &str, b: &str, tolerance: u8) -> Result<bool> {
    let (wa, ha, pa) = voxel_engine::headless::load_png(std::path::Path::new(a))?;
    let (wb, hb, pb) = voxel_engine::headless::load_png(std::path::Path::new(b))?;
    anyhow::ensure!(wa == wb && ha == hb, "image sizes differ");
    let (mut max, mut sum, mut over) = (0u8, 0u64, 0u64);
    for (x, y) in pa.chunks_exact(4).zip(pb.chunks_exact(4)) {
        let d = (0..3).map(|c| x[c].abs_diff(y[c])).max().unwrap();
        max = max.max(d);
        sum += d as u64;
        over += (d > tolerance) as u64;
    }
    let n = (wa as u64 * ha as u64) as f64;
    log::info!(
        "diff {a} vs {b}: max {max}/255, mean {:.4}/255, {over} px ({:.4}%) beyond tolerance {tolerance}",
        sum as f64 / n,
        over as f64 * 100.0 / n
    );
    Ok(over == 0)
}

/// Scripted camera motion for regression runs: per-frame deltas of a
/// camera moving `speed` m/s at 250 fps.
fn path_camera(base: Camera, path: &str, frame: u32) -> Camera {
    let (name, speed) = match path.split_once(':') {
        Some((n, s)) => (n, s.parse().unwrap_or(40.0)),
        None => (path, 40.0f32),
    };
    let step = speed / 250.0 * frame as f32;
    let b = base.basis();
    let mut cam = base;
    match name {
        "strafe" => cam.pos += b.x_axis * step,
        "forward" => cam.pos += b.z_axis * step,
        "rise" => cam.pos += Vec3::Y * step,
        "pan" => cam.yaw += 0.3f32.to_radians() * frame as f32,
        "fly" => {
            // forward flight with a slow turn and a gentle weave
            let f = frame as f32;
            cam.yaw += 0.08f32.to_radians() * f;
            cam.pitch += 0.02f32.to_radians() * (f * 0.05).sin();
            cam.pos += b.z_axis * step + b.x_axis * (f * 0.03).sin() * 0.6
                + Vec3::Y * (f * 0.02).sin() * 0.8;
        }
        other => panic!("unknown path {other} (strafe|forward|rise|pan|fly)[:speed]"),
    }
    cam
}

fn main() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    {
        let raw: Vec<String> = std::env::args().collect();
        if raw.len() >= 4 && raw[1] == "--diff" {
            let tol = raw.get(4).and_then(|t| t.parse().ok()).unwrap_or(0);
            let same = diff_images(&raw[2], &raw[3], tol)?;
            std::process::exit(if same { 0 } else { 1 });
        }
    }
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
                row.push_str(&format!("{:5.0}/{:3.0} ", h, d * 100.0));
            }
            log::info!("z{:+05}: {}", dz * 250, row);
        }
        return Ok(());
    }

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
    let gen_angle = (pix_angle * args.gen_bias) as f64;

    let mut world = cached_world(
        &format!(
            "alpine14n|seed={}|depth={}|gen={:.6}|pos={:.1},{:.1},{:.1}",
            args.seed, args.depth, gen_angle, pos.x, pos.y, pos.z
        ),
        "near",
        &source,
        &BuildParams {
            depth: args.depth,
            anchor_vox: [
                (pos.x / VOXEL_SIZE_M) as f64,
                (pos.y / VOXEL_SIZE_M) as f64,
                (pos.z / VOXEL_SIZE_M) as f64,
            ],
            gen_angle,
        },
        &registry,
    );

    // Far field: the same terrain at 16 m voxels over 4194 km, the near
    // world centred inside it; rays continue there once the near tree has
    // nothing finer to offer.
    const FAR_VOXEL_M: f64 = 16.0;
    const FAR_DEPTH: u32 = 9;
    let far_offset: f64 = (4_194_304.0 - world_m as f64) / 2.0 / FAR_VOXEL_M;
    let near_top_vox = world.top_vox() as f32;
    let mut far_top = 0.0;
    let far = if args.no_far {
        [0.0; 4]
    } else {
        let far_source = AlpineSource::with_voxel_size(args.seed as u64, FAR_VOXEL_M)
            .with_origin_offset(-far_offset * FAR_VOXEL_M, -far_offset * FAR_VOXEL_M);
        let far_world = cached_world(
            &format!(
                "alpine14far|seed={}|gen={:.6}|pos={:.1},{:.1},{:.1}|off={:.0}",
                args.seed, gen_angle, pos.x, pos.y, pos.z, far_offset
            ),
            "far",
            &far_source,
            &BuildParams {
                depth: FAR_DEPTH,
                anchor_vox: [
                    pos.x as f64 / FAR_VOXEL_M + far_offset,
                    pos.y as f64 / FAR_VOXEL_M,
                    pos.z as f64 / FAR_VOXEL_M + far_offset,
                ],
                gen_angle,
            },
            &registry,
        );
        far_top = far_world.top_vox() as f32;
        let idx = voxel_engine::world::append_world(&mut world, &far_world);
        [
            f32::from_bits(idx),
            far_offset as f32,
            (FAR_VOXEL_M / VOXEL_SIZE_M as f64) as f32,
            1.0,
        ]
    };
    let world_info = WorldInfo {
        root_size_vox: world.root_size_vox as f32,
        far,
        near_top_vox,
        far_top,
    };
    log::info!(
        "content tops out at {:.0} m (near tree), {:.0} m (far tree)",
        near_top_vox * VOXEL_SIZE_M,
        far_top * FAR_VOXEL_M as f32
    );

    let mut env = Environment::with_sun_angles(args.sun_az, args.sun_el);
    if let Some(h) = args.haze {
        env.haze = h;
    }
    env.exposure = args.exposure;

    let mut gpu = Gpu::new(args.view)?;

    // upload world
    let node_bytes: &[u8] = bytemuck::cast_slice(&world.nodes);
    let mat_bytes: &[u8] = bytemuck::cast_slice(&world.materials_packed);
    let normal_bytes: &[u8] = bytemuck::cast_slice(&world.normals_packed);
    let usage = vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_DST;
    let node_buf =
        gpu.create_buffer("nodes", node_bytes.len() as u64, usage, MemoryLocation::GpuOnly)?;
    let mat_buf =
        gpu.create_buffer("materials", mat_bytes.len() as u64, usage, MemoryLocation::GpuOnly)?;
    let normal_buf = gpu.create_buffer(
        "normals",
        normal_bytes.len() as u64,
        usage,
        MemoryLocation::GpuOnly,
    )?;
    gpu.upload_to_buffer(&node_buf, 0, node_bytes)?;
    gpu.upload_to_buffer(&mat_buf, 0, mat_bytes)?;
    gpu.upload_to_buffer(&normal_buf, 0, normal_bytes)?;
    log::info!(
        "world on GPU: {:.2} GB",
        (node_bytes.len() + mat_bytes.len() + normal_bytes.len()) as f64 / 1e9
    );
    // the CPU keeps the node tree (camera clearance queries); the rest
    // lives on the GPU only
    world.materials_packed = Vec::new();
    world.normals_packed = Vec::new();
    let world = std::sync::Arc::new(world);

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
                temporal_start: !args.no_ts,
                fullscreen: args.fullscreen,
                bench_secs: args.bench_secs,
                world: world_info,
                tree: world.clone(),
                materials: registry,
                env,
                light_budget: args.light_budget,
                spawn: pos,
                yaw: args.yaw_deg.to_radians(),
                pitch: args.pitch_deg.to_radians(),
            },
        );
    }

    let mut renderer = HeadlessRenderer::new(&mut gpu, args.width, args.height)?;
    renderer
        .inner
        .bind_world(&gpu, &node_buf, &mat_buf, &normal_buf, world_info);
    renderer.inner.set_materials(&mut gpu, &registry)?;
    renderer.inner.set_environment(env);
    renderer.inner.light_budget = args.light_budget;

    let cam = Camera {
        pos,
        yaw: args.yaw_deg.to_radians(),
        pitch: args.pitch_deg.to_radians(),
        fov_y,
    };
    let setup = FrameSetup {
        camera: cam,
        lod_bias: args.lod_bias,
        debug: args.debug,
        beam: !args.no_beam,
        checkerboard: !args.no_cb,
        temporal_start: !args.no_ts,
        clearance_vox: clearance(&world, &cam),
    };
    log::info!(
        "camera at {pos:?}, world {world_m:.0} m, clearance {:.2} m",
        setup.clearance_vox * VOXEL_SIZE_M
    );

    if args.yaw_sweep {
        for yaw_deg in (0..360).step_by(45) {
            let camera = Camera {
                yaw: (yaw_deg as f32).to_radians(),
                ..cam
            };
            let setup = FrameSetup { camera, ..setup };
            let mut times = Vec::new();
            for _ in 0..32 {
                times.push(renderer.render(&gpu, &setup)?);
            }
            let s = steady(&times);
            log::info!(
                "yaw {:3}: first {:.2} ms | steady {:.2} ms (trace {:.2} light {:.2} shade {:.2} resolve {:.2})",
                yaw_deg, times[0].total(), s.total(), s.trace, s.light, s.shade, s.resolve
            );
        }
    } else {
        let mut times = Vec::with_capacity(args.frames as usize);
        for i in 0..args.frames.max(1) {
            let setup = match &args.path {
                Some(p) => {
                    let camera = path_camera(cam, p, i);
                    FrameSetup {
                        camera,
                        clearance_vox: clearance(&world, &camera),
                        ..setup
                    }
                }
                None => setup,
            };
            times.push(renderer.render(&gpu, &setup)?);
        }
        let s = steady(&times);
        let mut totals: Vec<f64> = times[times.len() / 2..].iter().map(|t| t.total()).collect();
        totals.sort_by(|a, b| a.partial_cmp(b).unwrap());
        log::info!(
            "{} frame(s) @ {}x{}: first {:.2} ms | steady {:.2} ms = {:.0} fps, p99 {:.2} ms (pyramid {:.2} beam {:.2} schedule {:.2} trace {:.2} light {:.2} shade {:.2} resolve {:.2})",
            times.len(), args.width, args.height, times[0].total(),
            s.total(), 1000.0 / s.total(),
            totals[((totals.len() as f64 * 0.99) as usize).min(totals.len() - 1)],
            s.pyramid, s.beam, s.schedule, s.trace, s.light, s.shade, s.resolve
        );
        let mut pixels = renderer.read_pixels(&gpu)?;
        if args.flicker > 0 {
            // Temporal stability at rest: how much each pixel changes from
            // one frame to the next once everything has converged. Output
            // is a heat map of the mean change (x8, white = 32/255).
            let n = (args.width * args.height) as usize;
            let mut acc = vec![0u32; n];
            let mut prev = pixels.clone();
            for _ in 0..args.flicker {
                renderer.render(&gpu, &setup)?;
                let cur = renderer.read_pixels(&gpu)?;
                for (i, (a, b)) in prev.chunks_exact(4).zip(cur.chunks_exact(4)).enumerate() {
                    acc[i] += (0..3).map(|c| a[c].abs_diff(b[c]) as u32).max().unwrap();
                }
                prev = cur;
            }
            let f = args.flicker as f64;
            let mut vals: Vec<f64> = acc.iter().map(|&a| a as f64 / f).collect();
            for (px, v) in pixels.chunks_exact_mut(4).zip(&vals) {
                let h = (v * 8.0).min(255.0) as u8;
                px[0] = h;
                px[1] = h;
                px[2] = h;
            }
            let mean = vals.iter().sum::<f64>() / n as f64;
            let over2 = vals.iter().filter(|&&v| v > 2.0).count() as f64 * 100.0 / n as f64;
            let over8 = vals.iter().filter(|&&v| v > 8.0).count() as f64 * 100.0 / n as f64;
            vals.sort_by(|a, b| a.partial_cmp(b).unwrap());
            log::info!(
                "flicker over {} frames: mean {:.3}/255 per frame, p99 {:.2}, {:.2}% of pixels > 2, {:.3}% > 8",
                args.flicker, mean, vals[(n as f64 * 0.99) as usize], over2, over8
            );
        }
        save_png(&args.out, args.width, args.height, &pixels)?;
        log::info!("wrote {}", args.out.display());
    }

    renderer.destroy(&mut gpu);
    gpu.destroy_buffer(node_buf);
    gpu.destroy_buffer(mat_buf);
    gpu.destroy_buffer(normal_buf);
    Ok(())
}
