//! Byte and timestamp regression capture for the ordinary non-emitting palette.
use anyhow::Result;
use glam::DVec3;
use std::path::Path;
use voxel_engine::{
    gpu::Gpu,
    gpu_world::GpuWorld,
    headless::{save_png, HeadlessRenderer},
    types::{Camera, FrameSetup},
};
use voxel_scene::{OpenOptions, Overrides, Project, Registry, Scene};

#[test]
#[ignore = "1280x720 ordinary yard capture and Vulkan timestamps; run under the shared GPU lock"]
fn ordinary_yard() -> Result<()> {
    let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let scene = Scene::read(
        &project.scene("yard"),
        &Registry::core(),
        &Overrides::default(),
    )?;
    let built = scene.build_voxels(&OpenOptions {
        cache_dir: std::env::temp_dir().join("longvoxel-emissive-yard-cache"),
        gen_angle: 0.002,
        quick: None,
    })?;
    let mut gpu = Gpu::new(false)?;
    let world = GpuWorld::new(&mut gpu, &built.world, 64, 256)?;
    let (width, height) = (1280, 720);
    let mut renderer = HeadlessRenderer::new(&mut gpu, width, height)?;
    renderer
        .inner
        .bind_world(&gpu, &world.nodes, &world.mats, &world.normals, built.info);
    renderer.inner.set_materials(&mut gpu, scene.materials())?;
    renderer.inner.set_environment(scene.env());
    renderer
        .inner
        .set_local_lights(&mut gpu, scene.local_lights().1)?;
    let start = scene.start();
    let setup = FrameSetup {
        camera: Camera {
            pos: DVec3::from(start.at),
            yaw: start.yaw_deg.to_radians(),
            pitch: start.pitch_deg.to_radians(),
            fov_y: start.fov_deg.to_radians(),
        },
        lod_bias: 1.,
        debug: 0.,
        beam: false,
        checkerboard: true,
        quarter: true,
        eighth: false,
        sixteenth: false,
        temporal_start: true,
        eye_submerged: false,
        clearance_vox: 0.,
        time_s: 0.,
    };
    let mut times = Vec::new();
    for frame in 0..520 {
        let passes = renderer.render(&gpu, &setup)?;
        if frame >= 160 {
            times.push(passes.total());
        }
    }
    let rgba = renderer.read_pixels(&gpu)?;
    if let Some(out) = std::env::var_os("LV_YARD_CAPTURE") {
        save_png(Path::new(&out), width, height, &rgba)?;
    }
    let hash = rgba.iter().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x100000001b3)
    });
    times.sort_by(f64::total_cmp);
    eprintln!(
        "yard {hash:016x} GPU p50 {:.3} ms p99 {:.3} ms ({} frames)",
        times[times.len() / 2],
        times[times.len() * 99 / 100],
        times.len()
    );
    renderer.destroy(&mut gpu);
    world.destroy(&mut gpu);
    Ok(())
}
