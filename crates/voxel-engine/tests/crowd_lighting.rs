//! Regressions at a sharp shadow edge. The actor is always in the same
//! pose. A small discrete clock step takes the central column of its
//! light grid from shade to sun. Both states must be visible, with no
//! pulse in between or alternating parity after the transition.
use anyhow::Result;
use glam::{DVec3, Quat, Vec2, Vec3};
use voxel_engine::{
    atmosphere::Environment,
    crowd::{Frame, Instance, Model, Paint, Pose, SAMPLES},
    gpu::Gpu,
    gpu_world::GpuWorld,
    headless::HeadlessRenderer,
    material::{Material, MaterialRegistry},
    renderer::WorldInfo,
    source::{RegionClass, VoxelSource},
    types::{Camera, FrameSetup},
    world::{build_world, BuildParams},
};

struct Awning;

impl VoxelSource for Awning {
    fn classify(&self, [x, y, z]: [i64; 3], size: i64) -> RegionClass {
        if y >= 96 || y + size <= 80 || z >= 128 || x + size <= 96 || x >= 192 {
            RegionClass::Empty
        } else if y >= 80 && y + size <= 96 && z + size <= 128 && x >= 96 && x + size <= 192 {
            RegionClass::Solid(1)
        } else {
            RegionClass::Mixed
        }
    }

    fn sample_block(
        &self,
        origin: [i64; 3],
        cell: i64,
        mats: &mut [u8; 64],
        _: &mut [f32; 3],
    ) -> u64 {
        let mut mask = 0;
        for (i, m) in mats.iter_mut().enumerate() {
            let p = std::array::from_fn(|d| origin[d] + ((i >> (2 * d)) & 3) as i64 * cell);
            if self.classify(p, 1) == RegionClass::Solid(1) {
                *m = 1;
                mask |= 1u64 << i;
            }
        }
        mask
    }
}

#[test]
#[ignore = "requires a Vulkan device"]
fn clock_step_blends_visibility_at_an_awning_edge() -> Result<()> {
    let mut registry = MaterialRegistry::new();
    registry.set(1, "cover", Material::hard([0.3; 3], 0., 0.));
    let world = build_world(
        &Awning,
        &BuildParams {
            depth: 4,
            anchor_vox: [84., 47., 128.],
            gen_angle: 0.,
            prefabs: None,
        },
        &registry,
    );
    let mut model = Model::bake(
        &[([10, 30, 10], &[1; 3000])],
        &[Pose {
            rotation: Quat::IDENTITY,
            translation: Vec3::new(-0.3125, 0., -0.3125),
        }; SAMPLES],
    )?;
    model.set_paint(
        1,
        Paint {
            albedo: Vec3::new(0.55, 0.19, 0.05),
            roughness: 0.82,
            f0: 0.03,
            wrap: 0.1,
        },
    )?;
    let models = [model];
    let mut gpu = Gpu::new(false)?;
    let buffers = GpuWorld::new(&mut gpu, &world, 1, 4)?;
    const W: u32 = 320;
    const H: u32 = 180;
    let mut view = HeadlessRenderer::new(&mut gpu, W, H)?;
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
        view.set_effects(&mut gpu, Default::default())?;
        view.set_crowd(&mut gpu, &models, 4)?;
        let mut setup = FrameSetup {
            camera: Camera {
                pos: DVec3::new(5., 2.9375, 8.),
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
        let mut actors = Frame::default();
        actors.begin(&models, setup.camera, [W, H])?.push(
            0,
            Instance {
                at: DVec3::new(11.75, 2., 8.),
                facing: Vec2::new(-1., 1.).normalize(),
                phase: 0.,
                uniform: [0; 2],
                selected: false,
            },
        );
        let mut means = vec![];
        for i in 0..70 {
            if i == 0 || i == 30 {
                let z = if i == 0 { 0.0005 } else { -0.0005 };
                view.inner.set_environment(Environment {
                    sun_dir: Vec3::new(-1., 1., z).normalize(),
                    sun_radius: 0.0047,
                    ..Environment::default()
                });
            }
            setup.time_s = f64::from(i) / 120.;
            view.set_crowd_frame(&actors)?;
            view.render(&gpu, &setup)?;
            if i >= 26 {
                let px = view.read_pixels(&gpu)?;
                // Well inside the silhouette, on both frame slots.
                let mut sum = 0;
                for y in H / 2 - 6..H / 2 + 6 {
                    for x in W / 2 - 2..W / 2 + 2 {
                        sum += u32::from(px[4 * (y * W + x) as usize + 1]);
                    }
                }
                means.push(sum as f32 / 48.);
            }
        }
        Ok(means)
    })();
    view.destroy(&mut gpu);
    buffers.destroy(&mut gpu);
    let means = samples?;
    let change = means[means.len() - 1] - means[0];
    assert!(
        change.abs() > 15.,
        "expected a moving shadow, got {means:?}"
    );
    for p in means.windows(2) {
        let delta = (p[1] - p[0]) * change.signum();
        assert!((-1. ..=10.).contains(&delta), "flashing shadow {means:?}");
    }
    assert!(
        means[32..].iter().all(|v| (v - means[32]).abs() < 0.1),
        "unstable light {means:?}"
    );
    Ok(())
}
