//! LongVoxel test harness. Headless render → PNG, with GPU timing.

use anyhow::Result;
use glam::Vec3;
use voxel_engine::gpu::Gpu;
use voxel_engine::headless::{save_png, HeadlessRenderer};
use voxel_engine::types::Camera;

struct Args {
    width: u32,
    height: u32,
    out: std::path::PathBuf,
    frames: u32,
    pos: Vec3,
    yaw_deg: f32,
    pitch_deg: f32,
}

fn parse_args() -> Args {
    let mut a = Args {
        width: 2560,
        height: 1440,
        out: "out.png".into(),
        frames: 1,
        pos: Vec3::new(0.0, 2.0, 0.0),
        yaw_deg: 0.0,
        pitch_deg: 0.0,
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
                a.pos = Vec3::new(v[0], v[1], v[2]);
            }
            "--yaw" => a.yaw_deg = val().parse().unwrap(),
            "--pitch" => a.pitch_deg = val().parse().unwrap(),
            other => panic!("unknown flag {other}"),
        }
    }
    a
}

fn main() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args = parse_args();

    let mut gpu = Gpu::new(false)?;
    let mut renderer =
        HeadlessRenderer::new(&mut gpu, args.width, args.height, voxel_engine::shaders::TRACE)?;

    let cam = Camera {
        pos: args.pos,
        yaw: args.yaw_deg.to_radians(),
        pitch: args.pitch_deg.to_radians(),
        fov_y: 60f32.to_radians(),
    };

    let mut times = Vec::with_capacity(args.frames as usize);
    let mut pixels = Vec::new();
    for i in 0..args.frames {
        let push = cam.push(args.width, args.height, i as f32 / 60.0, 0.0);
        let (px, gpu_ms) = renderer.render(&gpu, &push)?;
        times.push(gpu_ms);
        pixels = px;
    }

    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let median = times[times.len() / 2];
    let worst = *times.last().unwrap();
    log::info!(
        "{} frame(s) @ {}x{}: median {:.3} ms, worst {:.3} ms ({:.0} / {:.0} fps)",
        args.frames, args.width, args.height, median, worst,
        1000.0 / median, 1000.0 / worst
    );

    save_png(&args.out, args.width, args.height, &pixels)?;
    log::info!("wrote {}", args.out.display());

    renderer.destroy(&mut gpu);
    Ok(())
}
