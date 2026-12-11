use anyhow::{ensure, Result};
use glam::DVec3;
use std::path::Path;
use voxel_engine::{
    effects::{Effects, Wind},
    gpu::Gpu,
    gpu_world::GpuWorld,
    headless::HeadlessRenderer,
    renderer::WorldInfo,
    types::{Camera, FrameSetup},
};
use voxel_scene::{OpenOptions, Overrides, Registry, Scene};

struct Capture {
    frames: Vec<Vec<u8>>,
    started_rays: [u32; 3],
}

fn capture(
    gpu: &mut Gpu,
    world: &GpuWorld,
    info: WorldInfo,
    scene: &Scene,
    beam: bool,
    far_only_world: bool,
) -> Result<Capture> {
    let mut view = HeadlessRenderer::new(gpu, 321, 181)?;
    let result = (|| {
        view.inner
            .bind_world(gpu, &world.nodes, &world.mats, &world.normals, info);
        view.inner.set_materials(gpu, scene.materials())?;
        view.inner.set_environment(scene.env());
        let mut frame = FrameSetup {
            camera: Camera {
                pos: DVec3::from_array(scene.start().at),
                yaw: 0.,
                pitch: 0.,
                fov_y: 60f32.to_radians(),
            },
            lod_bias: 1.,
            debug: 8.,
            beam,
            checkerboard: false,
            quarter: false,
            eighth: false,
            sixteenth: false,
            temporal_start: false,
            eye_submerged: false,
            clearance_vox: 0.,
            time_s: 0.,
        };
        let mut frames = Vec::new();
        for i in 0..28 {
            if i == 1 {
                // Strafe and turn past the thin silhouette. The farther view
                // is raised above the cleared near tree and looks up at the far wall.
                frame.camera.pos += DVec3::new(1.375, 1.25, 1.375);
                frame.camera.yaw = -0.04;
                if far_only_world {
                    frame.camera.pitch = 0.10;
                }
            }
            if i == 3 {
                frame.temporal_start = true;
                let wind = Wind {
                    direction: [0., 1.],
                    strength: 2.,
                    gust_m: 4.,
                    speed_m_s: 1.,
                    reach_m: 30.,
                };
                view.set_effects(
                    gpu,
                    Effects {
                        wind: Some(wind),
                        ..Default::default()
                    },
                )?;
            }
            if i >= 20 {
                frame.checkerboard = true;
                frame.quarter = true;
                frame.camera.pos.z += 0.16;
            }
            frame.time_s = i as f64 / 60.;
            view.render(gpu, &frame)?;
            if matches!(i, 0 | 1 | 19 | 27) {
                frames.push(view.read_pixels(gpu)?);
            }
        }
        // Trace statistics change the debug image. Collect them after the
        // image comparisons so regular lighting never enters their history.
        view.set_effects(gpu, Effects::default())?;
        frame.checkerboard = false;
        frame.temporal_start = false;
        frame.debug = 2.;
        let mut started_rays = [0; 3];
        for (slot, (eye, lod)) in [
            ([21.375, 10.375, 33.375], 1.),
            ([21.375, 10.375, 33.375], 512.),
            ([27.25, 9.125, 26.25], 1.),
        ]
        .into_iter()
        .enumerate()
        {
            frame.camera.pos = DVec3::from_array(eye);
            frame.lod_bias = lod;
            view.render(gpu, &frame)?;
            started_rays[slot] = view.take_trace_stats()[64..72].iter().sum();
        }
        Ok(Capture {
            frames,
            started_rays,
        })
    })();
    view.destroy(gpu);
    result
}

#[test]
#[ignore = "requires Vulkan"]
fn beam_preserves_foreground_posts_sway_and_far_geometry() -> Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/beam-posts.scene.ron");
    let scene = Scene::read(&path, &Registry::core(), &Overrides::default())?;
    let mut built = scene.build_voxels(&OpenOptions {
        cache_dir: std::env::temp_dir().join("longvoxel-beam-posts"),
        gen_angle: 0.001,
        quick: None,
    })?;
    let mut gpu = Gpu::new(false)?;
    let world = GpuWorld::new(&mut gpu, &built.world, 64, 256)?;
    let result = (|| {
        for far_only_world in [false, true] {
            if far_only_world {
                // Leave the authored posts and wall in the far tree only. Above
                // the near ceiling, an ascending ray can enter the far tree at t=0.
                built.world.nodes[0].mask = [0; 2];
                gpu.upload_to_buffer(&world.nodes, 0, bytemuck::bytes_of(&built.world.nodes[0]))?;
                built.info.near_top_vox = 0.;
            }
            let a = capture(&mut gpu, &world, built.info, &scene, false, far_only_world)?;
            let b = capture(&mut gpu, &world, built.info, &scene, true, far_only_world)?;
            for (i, (expected, actual)) in a.frames.iter().zip(&b.frames).enumerate() {
                let foreground = expected
                    .chunks_exact(4)
                    .filter(|p| p[0] > 150 && p[1] < 100)
                    .count();
                ensure!(
                    foreground > 60,
                    "no posts in sample {i} (far only {far_only_world})"
                );
                let lost = expected
                    .chunks_exact(4)
                    .zip(actual.chunks_exact(4))
                    .filter(|(x, y)| x != y)
                    .count();
                ensure!(lost == 0, "{lost} changed pixels in sample {i} (far only {far_only_world}, {foreground} foreground)");
            }
            ensure!(a.started_rays == [0; 3], "reference advanced rays");
            ensure!(
                b.started_rays[1..] == [0, 0],
                "coarse LOD or occupied eye advanced rays {:?}",
                b.started_rays
            );
            eprintln!("far only {far_only_world}: {} moving rays used certified starts; {} pixel-exact frames", b.started_rays[0], a.frames.len());
            if far_only_world {
                ensure!(
                    b.started_rays == [0; 3],
                    "near-only bound crossed the far handoff"
                );
            } else {
                ensure!(
                    b.started_rays[0] > 0,
                    "beam failed to advance any rays on the moving frame"
                );
            }
        }
        Ok(())
    })();
    world.destroy(&mut gpu);
    result
}
