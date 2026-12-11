//! Exercise the far side of 12-bit pixel and 4096-tile boundaries.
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
    let mut materials = MaterialRegistry::new();
    materials.set(1, "red", Material::hard([0.9, 0.03, 0.01], 0., 0.));
    let world = build_world(
        &RedGround,
        &BuildParams {
            depth: 4,
            anchor_vox: [128., 272., 128.],
            gen_angle: 0.,
            prefabs: None,
        },
        &materials,
    );
    let mut gpu = Gpu::new(false)?;
    let buffers = GpuWorld::new(&mut gpu, &world, 1, 4)?;
    let mut view = HeadlessRenderer::new(&mut gpu, WIDTH, HEIGHT)?;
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
    let result = (|| -> Result<()> {
        view.inner.set_materials(&mut gpu, &materials)?;
        view.inner.set_environment(Environment::default());
        view.set_effects(&mut gpu, Default::default())?;
        let mut frame = FrameSetup {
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
        for sparse in [false, true] {
            frame.checkerboard = sparse;
            frame.quarter = sparse;
            view.inner.discard_camera_history();
            for _ in 0..if sparse { 6 } else { 2 } {
                view.render(&gpu, &frame)?;
            }
            let rgba = view.read_pixels(&gpu)?;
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
    })();
    view.destroy(&mut gpu);
    buffers.destroy(&mut gpu);
    result
}
