//! A stepped partition just in front of a dark tiled floor. The box
//! is closed on every side, including behind the moving eye. No camera
//! ray or light path through the room can legitimately see the sun.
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

struct Room;
impl VoxelSource for Room {
    fn classify(&self, _: [i64; 3], _: i64) -> RegionClass {
        RegionClass::Mixed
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
            let [x, y, z] = std::array::from_fn(|j| origin[j] + (i >> (2 * j) & 3) as i64 * cell);
            let edge = 91 + (x - 84).div_euclid(3);
            let partition = (80..178).contains(&x) && (edge - 9..edge).contains(&z);
            let panel = (126..162).contains(&x) && z == 148
                || (150..154).contains(&z) && (126..130).contains(&x);
            if !(27..216).contains(&x)
                || !(78..142).contains(&y)
                || !(33..222).contains(&z)
                || partition
                || panel
            {
                *m = if y < 78 { 1 } else { 2 };
                mask |= 1u64 << i;
            }
        }
        mask
    }
}
#[test]
#[ignore = "requires a Vulkan device"]
fn no_daylight_between_the_wall_and_floor() -> Result<()> {
    let mut registry = MaterialRegistry::new();
    registry.set(
        1,
        "tile",
        Material::hard([0.26, 0.19, 0.127], 0., 0.).finished(0.76, 0.03),
    );
    registry.set(
        2,
        "wood",
        Material::hard([0.084, 0.033, 0.017], 0., 0.).finished(0.74, 0.03),
    );
    let world = build_world(
        &Room,
        &BuildParams {
            depth: 4,
            anchor_vox: [61., 104., 119.],
            gen_angle: 0.,
            prefabs: None,
        },
        &registry,
    );
    let mut gpu = Gpu::new(false)?;
    let buffers = GpuWorld::new(&mut gpu, &world, 1, 4)?;
    let width = 640;
    let mut view = HeadlessRenderer::new(&mut gpu, width, width * 9 / 16)?;
    view.inner.bind_world(
        &gpu,
        &buffers.nodes,
        &buffers.mats,
        &buffers.normals,
        WorldInfo {
            root_size_vox: world.root_size_vox as f32,
            near_top_vox: world.top_vox() as f32,
            ..Default::default()
        },
    );
    let result = (|| -> Result<()> {
        view.inner.set_materials(&mut gpu, &registry)?;
        view.inner.set_environment(Environment {
            exposure: 1.,
            ..Default::default()
        });
        view.set_effects(&mut gpu, Default::default())?;
        view.set_sharpness(&gpu, 0.55)?;
        let camera = |step: i32| {
            let t = step as f64;
            Camera {
                pos: DVec3::new(50. + t * 0.21, 104., 119. + t * 0.35) / 16.,
                yaw: (0.008 * t).sin() as f32 * 0.23,
                pitch: -0.21,
                fov_y: 55f32.to_radians(),
            }
        };
        let mut setup = FrameSetup {
            camera: camera(-32),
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
        let peak = |rgba: &[u8]| {
            rgba.chunks_exact(4)
                .map(|c| c[0].max(c[1]).max(c[2]))
                .max()
                .unwrap()
        };
        // Exercise the player resolve and both visibility channels. Give
        // the initial demand time to settle. A single newly exposed sliver
        // of a large face must not brighten on its first visible frame.
        for debug in [0., 6., 7.] {
            setup.debug = debug;
            setup.camera = camera(-32);
            view.inner.discard_camera_history();
            for _ in 0..52 {
                view.render(&gpu, &setup)?;
            }
            let rest = peak(&view.read_pixels(&gpu)?);
            assert!(rest < 25, "mode {debug}, unexpected light at rest ({rest})");
            for i in -31..=32 {
                setup.camera = camera(i);
                view.render(&gpu, &setup)?;
                let moving = peak(&view.read_pixels(&gpu)?);
                assert!(
                    moving <= rest + 8,
                    "mode {debug}, step {i}, intensity {moving} vs {rest} at rest"
                );
            }
        }
        Ok(())
    })();
    view.destroy(&mut gpu);
    buffers.destroy(&mut gpu);
    result
}
