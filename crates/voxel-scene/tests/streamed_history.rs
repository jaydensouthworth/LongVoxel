//! Stationary-camera regression for the initial upload of authored geometry.
use anyhow::Result;
use glam::DVec3;
use std::{
    path::Path,
    time::{Duration, Instant},
};
use voxel_engine::{
    gpu::Gpu,
    gpu_world::GpuWorld,
    headless::HeadlessRenderer,
    stream::{StreamInit, Streamer},
    types::{Camera, FrameSetup},
};
use voxel_scene::{OpenOptions, Overrides, Registry, Scene};

#[test]
#[ignore = "requires Vulkan"]
fn stationary_camera_sees_late_placements_without_waiting_for_history() -> Result<()> {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/scenes/waystation/waystation.scene.ron");
    let scene = Scene::read(&file, &Registry::core(), &Overrides::default())?;
    let opts = OpenOptions {
        cache_dir: std::env::temp_dir().join("lv-gate-tests"),
        gen_angle: 0.001,
        quick: None,
    };
    let (built, boxes) = scene.build_streamed_voxels(&opts)?;
    assert!(!boxes.is_empty());
    let view = scene.start();
    let eye = scene.anchor();
    let mut setup = FrameSetup {
        camera: Camera {
            pos: DVec3::from(eye),
            yaw: view.yaw_deg.to_radians(),
            pitch: view.pitch_deg.to_radians(),
            fov_y: view.fov_deg.to_radians(),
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
    let mut gpu = Gpu::new(false)?;
    let mut r = HeadlessRenderer::new(&mut gpu, 961, 607)?;
    let mut world = GpuWorld::new(&mut gpu, &built.world, 1 << 17, 1 << 20)?;
    r.inner.bind_world(
        &mut gpu,
        &world.nodes,
        &world.mats,
        &world.normals,
        built.info,
    );
    r.inner.set_materials(&mut gpu, scene.materials())?;
    r.inner.set_environment(scene.env());
    let stream = Streamer::new(StreamInit {
        nodes: built.world.nodes,
        normals: bytemuck::cast_slice(&built.world.normals_packed).to_vec(),
        mats_used: built.world.material_count as u32,
        node_cap: world.node_cap,
        mat_cap: world.mat_cap,
        trees: built.trees,
        registry: scene.materials().clone(),
        gen_angle: opts.gen_angle,
        built_for: eye,
        hysteresis: Some(1.0),
    });
    stream.set_camera(eye);
    for b in boxes {
        stream.rebuild_world(b.lo, b.hi);
    }
    // Hold back the uploads until the renderer has settled on the bare
    // ground. Any invalidation at the time of the request would be stale.
    for _ in 0..128 {
        r.render(&gpu, &setup)?;
    }
    let bare = r.read_world_depth(&gpu)?;
    let start = Instant::now();
    let mut packets = vec![];
    loop {
        stream.set_camera(eye);
        packets.extend(stream.drain(usize::MAX));
        if stream.settled() {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(1));
    }
    r.render_streamed(&gpu, &mut world, &packets, &setup)?;
    for _ in 1..8 {
        r.render(&gpu, &setup)?;
    }
    let early = r.read_world_depth(&gpu)?;
    setup.temporal_start = false;
    for _ in 0..32 {
        r.render(&gpu, &setup)?;
    }
    let reference = r.read_world_depth(&gpu)?;
    r.destroy(&mut gpu);
    world.destroy(&mut gpu);
    // Exclude antialiased edges. A hole in any gate shows sky or the
    // ground behind it, several metres past the face of the gate.
    let w = 961;
    let mut faces = 0;
    let mut missed = 0;
    for (i, &depth) in reference.iter().enumerate() {
        if !depth.is_finite() || bare[i] < depth + 1. || i < 2 * w || i + 2 * w >= reference.len() {
            continue;
        }
        if [i - 2, i + 2, i - 2 * w, i + 2 * w]
            .iter()
            .all(|&j| (depth - reference[j]).abs() < 0.2)
        {
            faces += 1;
            if !early[i].is_finite() || (depth - early[i]).abs() > 0.5 {
                missed += 1;
            }
        }
    }
    eprintln!("{faces} gate interior pixels, {missed} missed after two quarter-rate cycles");
    assert_eq!(
        stream
            .stats()
            .out_of_space
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
    assert!(packets.iter().any(|p| p.rebuilt.is_some()));
    assert!(faces > 100_000);
    assert!(missed * 1000 < faces);
    Ok(())
}
