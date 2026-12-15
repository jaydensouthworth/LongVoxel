use anyhow::Result;
use glam::DVec3;
use voxel_engine::{
    atmosphere::Environment,
    gpu::Gpu,
    gpu_world::GpuWorld,
    headless::HeadlessRenderer,
    material::{Material, MaterialRegistry},
    renderer::WorldInfo,
    source::{RegionClass, VoxelSource},
    types::{Camera, FrameSetup},
    world::{build_world, BuildParams},
};

const WIDTH: usize = 320;
const HEIGHT: usize = 180;

// The camera looks across the top of a 16 m solid cube, with sky above the horizon.
struct Ground;

impl VoxelSource for Ground {
    fn classify(&self, _: [i64; 3], _: i64) -> RegionClass {
        RegionClass::Solid(1)
    }

    fn sample_block(&self, _: [i64; 3], _: i64, mats: &mut [u8; 64], _: &mut [f32; 3]) -> u64 {
        mats.fill(1);
        u64::MAX
    }
}

// Mean red level for each of the 16 pixel positions in a repeating 4x4 tile.
// Averaging the whole patch together would hide a single dark phase.
fn sky_phases(pixels: &[u8]) -> [f32; 16] {
    let mut sums = [0u32; 16];
    for y in 12..28 {
        for x in 192..256 {
            sums[(y % 4) * 4 + x % 4] += u32::from(pixels[(y * WIDTH + x) * 4]);
        }
    }
    sums.map(|s| s as f32 / 64.0)
}

#[test]
#[ignore = "requires a Vulkan device"]
fn sixteenth_rate_sky_stays_at_the_new_exposure_after_a_camera_cut() -> Result<()> {
    let mut registry = MaterialRegistry::new();
    registry.set(1, "ground", Material::hard([0.2; 3], 0., 0.));
    let world = build_world(
        &Ground,
        &BuildParams {
            depth: 4,
            anchor_vox: [64., 274., 128.],
            gen_angle: 0.,
            prefabs: None,
        },
        &registry,
    );
    let mut gpu = Gpu::new(false)?;
    let buffers = GpuWorld::new(&mut gpu, &world, 1, 4)?;
    let mut view = HeadlessRenderer::new(&mut gpu, WIDTH as u32, HEIGHT as u32)?;
    view.inner.bind_world(
        &gpu,
        &buffers.nodes,
        &buffers.mats,
        &buffers.normals,
        WorldInfo {
            root_size_vox: world.root_size_vox as f32,
            near_top_vox: world.top_vox() as f32,
            ..WorldInfo::default()
        },
    );
    let samples = (|| -> Result<_> {
        view.inner.set_materials(&mut gpu, &registry)?;
        let mut env = Environment {
            exposure: 0.5,
            ..Environment::default()
        };
        view.inner.set_environment(env);
        view.set_effects(&mut gpu, Default::default())?;
        let mut frame = FrameSetup {
            camera: Camera {
                pos: DVec3::new(4., 17.1, 8.),
                yaw: 0.,
                pitch: 0.,
                fov_y: 55f32.to_radians(),
            },
            lod_bias: 1.,
            debug: 0.,
            beam: false,
            checkerboard: true,
            quarter: true,
            eighth: true,
            sixteenth: true,
            temporal_start: true,
            eye_submerged: false,
            clearance_vox: 0.,
            time_s: 0.,
        };

        // Cut on phase 15. The next sparse frame wraps to phase 0, where a
        // pattern stamp used to identify stale out-of-turn colour as current.
        for _ in 0..31 {
            view.render(&gpu, &frame)?;
        }
        let before = sky_phases(&view.read_pixels(&gpu)?);
        frame.camera.fov_y = 28f32.to_radians();
        env.exposure = 3.;
        view.inner.set_environment(env);
        view.inner.discard_camera_history();
        let mut after = Vec::new();
        for _ in 0..=16 {
            view.render(&gpu, &frame)?;
            after.push(sky_phases(&view.read_pixels(&gpu)?));
        }
        // Independent full-rate reference at the same lens and exposure.
        let full = FrameSetup {
            checkerboard: false,
            quarter: false,
            eighth: false,
            sixteenth: false,
            ..frame
        };
        view.inner.discard_camera_history();
        view.render(&gpu, &full)?;
        Ok((before, after, sky_phases(&view.read_pixels(&gpu)?)))
    })();
    view.destroy(&mut gpu);
    buffers.destroy(&mut gpu);
    let (before, after, reference) = samples?;
    assert!(
        reference[0] - before[0] > 20.,
        "the exposure cut must change the sky"
    );
    for (frame, patch) in after.iter().enumerate() {
        for (phase, (&actual, expected)) in patch.iter().zip(reference).enumerate() {
            assert!((actual - expected).abs() <= 3.,
                "post-cut frame {frame}, sky pixel phase {phase}: red {actual:.2}, full-rate {expected:.2}");
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires a Vulkan device"]
fn new_near_detail_displaces_a_coarse_silhouette_in_a_few_visits() -> Result<()> {
    use voxel_engine::stream::Packet;
    let mut registry = MaterialRegistry::new();
    registry.set(1, "stone", Material::hard([0.018, 0.026, 0.041], 0., 0.));
    let world = build_world(
        &Ground,
        &BuildParams {
            depth: 4,
            anchor_vox: [64., 274., 128.],
            gen_angle: 0.,
            prefabs: None,
        },
        &registry,
    );
    let mut gpu = Gpu::new(false)?;
    let mut buffers = GpuWorld::new(&mut gpu, &world, 1, 4)?;
    let mut view = HeadlessRenderer::new(&mut gpu, WIDTH as u32, HEIGHT as u32)?;
    view.inner.bind_world(
        &gpu,
        &buffers.nodes,
        &buffers.mats,
        &buffers.normals,
        WorldInfo {
            root_size_vox: world.root_size_vox as f32,
            near_top_vox: world.top_vox() as f32,
            ..WorldInfo::default()
        },
    );
    let result = (|| -> Result<_> {
        view.inner.set_materials(&mut gpu, &registry)?;
        view.inner.set_environment(Environment::default());
        view.set_effects(&mut gpu, Default::default())?;
        let mut frame = FrameSetup {
            camera: Camera {
                pos: DVec3::new(4., 17.1, 8.),
                yaw: 0.,
                pitch: 0.,
                fov_y: 55f32.to_radians(),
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
        for _ in 0..124 {
            view.render(&gpu, &frame)?;
        }
        let before = view.read_pixels(&gpu)?;
        // The coarse node had covered the whole foreground. The
        // incoming page opens it up to sky. The camera never moves.
        let mut packet = Packet {
            blob: vec![0; 16],
            nearest: 17.,
            refinement_clearance: Some((frame.camera.pos.to_array(), 17.)),
            refined: Some(voxel_engine::place::VoxelBox { lo: [0; 3], hi: [255; 3] }),
            ..Packet::default()
        };
        // The far lip of the cube cuts through the middle of a row of
        // pixels. Check a complete set of jitter phases twice, first at
        // rest and then with a refinement *box* crossing the same rays.
        // A box can bound thousands of changes, leaving the surface in
        // most of its pixels untouched. Neither case should make that
        // silhouette flash. Measure individual pixels, not a frame mean.
        let mut worst = [0; 2];
        for (case, peak) in worst.iter_mut().enumerate() {
            if case == 1 {
                view.inner.take_window(std::slice::from_ref(&packet));
            }
            for _ in 0..32 {
                view.render(&gpu, &frame)?;
                let pixels = view.read_pixels(&gpu)?;
                for y in HEIGHT / 2 + 12..HEIGHT / 2 + 20 {
                    for x in WIDTH / 4..3 * WIDTH / 4 {
                        let offset = (y * WIDTH + x) * 4;
                        *peak = (*peak).max(before[offset].abs_diff(pixels[offset]));
                    }
                }
            }
        }
        packet.regions[0].push((0, 0, 16));
        view.render_streamed(&gpu, &mut buffers, std::slice::from_ref(&packet), &frame)?;
        for _ in 1..20 {
            view.render(&gpu, &frame)?;
        }
        let after = view.read_pixels(&gpu)?;
        frame.checkerboard = false;
        frame.quarter = false;
        view.inner.discard_camera_history();
        view.render(&gpu, &frame)?;
        let sky = view.read_pixels(&gpu)?;
        // Reverse the change with no intervening motion. All previous
        // depths now reach the sky. A new page must be able to insert
        // a surface in front of that history, even on late rest tiles.
        frame.checkerboard = true;
        frame.quarter = true;
        for _ in 0..32 { view.render(&gpu, &frame)?; }
        packet.blob.copy_from_slice(bytemuck::bytes_of(&world.nodes[0]));
        packet.added_cells = std::sync::Arc::from([packet.refined.unwrap()]);
        view.render_streamed(&gpu, &mut buffers, &[packet], &frame)?;
        for _ in 1..20 { view.render(&gpu, &frame)?; }
        Ok((before, after, sky, worst, view.read_pixels(&gpu)?))
    })();
    view.destroy(&mut gpu);
    buffers.destroy(&mut gpu);
    let (before, after, expected, worst, restored) = result?;
    assert!(worst.iter().all(|&v| v <= 2), "stationary edge changed by {worst:?}");
    let mut count = 0;
    let mut error = 0;
    let mut missed = 0;
    for (((a, b), e), r) in before.iter().zip(&after).zip(&expected).zip(&restored) {
        if e.abs_diff(*a) > 45 {
            count += 1;
            error += u32::from(e.abs_diff(*b));
            missed += u32::from(r.abs_diff(*a));
        }
    }
    assert!(count > WIDTH * HEIGHT / 3, "only {count} channels changed");
    let mean = error as f32 / count as f32;
    eprintln!("{count} changed channels, mean residual after five samples {mean:.3}");
    assert!(mean < 12.);
    let missed = missed as f32 / count as f32;
    assert!(missed < 12., "restored foreground residual after five visits {missed:.3}");
    Ok(())
}
