//! Project a thin periodic pattern through the real temporal and
//! display passes. Integrating its coverage gives a reference for each
//! frame, even for fractional motion. A pair of differently timed screen
//! grabs of a moving camera cannot distinguish shimmer from true movement.

use anyhow::Result;
use glam::{DVec3, Vec3};
use voxel_engine::{
    atmosphere::{Backdrop, Environment},
    gpu::Gpu,
    gpu_world::GpuWorld,
    headless::HeadlessRenderer,
    material::{Material, MaterialRegistry},
    renderer::WorldInfo,
    source::{RegionClass, VoxelSource},
    types::{Camera, FrameSetup},
    world::{build_world, BuildParams},
};

const W: usize = 320;
const H: usize = 180;
const START: usize = 102;
const N: usize = 116;
const X: i64 = 196;
const DIST: f32 = 170.;

// Every five voxels, two light and three dark. The camera initially
// faces +X and its right points towards +Z.
struct Battens;

impl VoxelSource for Battens {
    fn classify(&self, [x, _, _]: [i64; 3], size: i64) -> RegionClass {
        if x >= X + 4 || x + size <= X {
            RegionClass::Empty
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
            let x = origin[0] + (i & 3) as i64 * cell;
            let z = origin[2] + (i >> 4) as i64 * cell;
            if (X..X + 4).contains(&x) {
                *m = if z % 5 < 2 { 2 } else { 1 };
                mask |= 1u64 << i;
            }
        }
        mask
    }
}

#[derive(Debug, Copy, Clone)]
enum Motion {
    Pan(f32),
    Strafe(f32),
    BackUp,
}

impl Motion {
    fn camera(self, step: i32, focal: f32) -> Camera {
        let t = step as f32;
        let (x, z, yaw) = match self {
            Self::Pan(pixels) => (0., 0., t * pixels / focal),
            Self::Strafe(pixels) => (0., t * pixels * DIST / focal, 0.),
            Self::BackUp => (-t * 0.76, 0., 0.),
        };
        Camera {
            pos: DVec3::new((X as f64 - DIST as f64) + x as f64, 128., 128. + z as f64) / 16.,
            yaw,
            pitch: 0.,
            fov_y: 55f32.to_radians(),
        }
    }
}

fn coverage(camera: &Camera, focal: f32, x: usize) -> f32 {
    let project = |u: f32| {
        camera.pos.z as f32 * 16.
            + (X as f32 - camera.pos.x as f32 * 16.) * (camera.yaw + (u / focal).atan()).tan()
    };
    let lit = |z: f32| 2. * (z / 5.).floor() + z.rem_euclid(5.).min(2.);
    let at = x as f32 - W as f32 / 2.;
    let (a, b) = (project(at), project(at + 1.));
    (lit(b) - lit(a)) / (b - a)
}

fn profile(image: &[u8]) -> ([f32; N], f32) {
    // Identical rows in this region. Keep the deviation too, as averaging
    // neighbouring lines can completely hide a checkerboard artifact.
    let mut stripes = 0.;
    let line = std::array::from_fn(|i| {
        let values = (84..96).map(|y| image[4 * (y * W + START + i)] as f32);
        let mean = values.clone().sum::<f32>() / 12.;
        stripes += values.map(|b| (b - mean).abs()).sum::<f32>() / 12.;
        mean
    });
    (line, stripes / N as f32)
}

#[test]
#[ignore = "requires a Vulkan device"]
fn fine_trim_keeps_its_position_and_contrast_through_a_turn_and_a_stop() -> Result<()> {
    let mut registry = MaterialRegistry::new();
    registry.set(1, "dark", Material::hard([0.025; 3], 0., 0.));
    registry.set(2, "light", Material::hard([0.62; 3], 0., 0.));
    let world = build_world(
        &Battens,
        &BuildParams {
            depth: 4,
            anchor_vox: [26., 128., 128.],
            gen_angle: 0.,
            prefabs: None,
        },
        &registry,
    );
    let mut gpu = Gpu::new(false)?;
    let buffers = GpuWorld::new(&mut gpu, &world, 1, 4)?;
    let mut view = HeadlessRenderer::new(&mut gpu, W as u32, H as u32)?;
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
            sun_intensity: 0.,
            exposure: 1.,
            backdrop: Some(Backdrop {
                color: Vec3::ZERO,
                ambient: Vec3::ONE,
                stars: 0.,
                seed: 0,
            }),
            ..Environment::default()
        });
        view.set_effects(&mut gpu, Default::default())?;
        view.set_sharpness(&gpu, 0.55)?;
        let focal = H as f32 * 0.5 / 27.5f32.to_radians().tan();
        let mut frame = FrameSetup {
            camera: Motion::Pan(0.).camera(0, focal),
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
        for _ in 0..96 {
            view.render(&gpu, &frame)?;
        }
        let (initial, _) = profile(&view.read_pixels(&gpu)?);
        let dark = initial.iter().copied().fold(255., f32::min);
        let range = initial.iter().copied().fold(0., f32::max) - dark;
        assert!(range > 120., "reference pattern lost contrast ({range})");
        use Motion::*;
        for motion in [
            Pan(0.068),
            Pan(0.485),
            Pan(-0.41),
            Pan(1.13),
            Strafe(0.535),
            Strafe(-1.5),
            BackUp,
        ] {
            frame.camera = motion.camera(-31, focal);
            view.inner.discard_camera_history();
            for _ in 0..65 {
                view.render(&gpu, &frame)?;
            }
            let mut last = [0.; N];
            let mut prev_error = [0.; N];
            let (mut error, mut pulse, mut stripes, mut contrast) = (0., 0., 0., 0.);
            for step in -30..=16 {
                frame.camera = motion.camera(step, focal);
                view.render(&gpu, &frame)?;
                let (row, dev) = profile(&view.read_pixels(&gpu)?);
                for (i, &p) in row.iter().enumerate() {
                    let e = (p - dark) / range - coverage(&frame.camera, focal, START + i);
                    // Skip the acceleration from rest and measure a complete
                    // 32-frame cycle, including every quarter-rate phase.
                    if step > -16 {
                        error += e.abs();
                        pulse += (e - prev_error[i]).abs();
                        if i > 0 {
                            contrast += (row[i - 1] - p).abs() / range;
                        }
                    }
                    prev_error[i] = e;
                }
                if step > -16 {
                    stripes += dev / range;
                }
                last = row;
            }
            let n = (N * 32) as f32;
            let (error, pulse, contrast, stripes) =
                (error / n, pulse / n, contrast / n, stripes / 32.);
            let limits = match motion {
                Pan(_) => (0.095, 0.140, 0.350, 0.046),
                Strafe(_) => (0.112, 0.201, 0.341, 0.055),
                BackUp => (0.123, 0.050, 0.335, 0.028),
            };
            eprintln!("{motion:?} error {error:.4}, flicker {pulse:.4}, contrast {contrast:.4}, row variation {stripes:.4}");
            assert!(
                error < limits.0 && pulse < limits.1 && contrast > limits.2 && stripes < limits.3,
                "unstable {motion:?}"
            );
            for step in 0..84 {
                view.render(&gpu, &frame)?;
                let (row, _) = profile(&view.read_pixels(&gpu)?);
                let delta = row
                    .iter()
                    .zip(last)
                    .map(|(&a, b)| (a - b).abs())
                    .fold(0., f32::max);
                if step == 0 {
                    assert!(delta < 9., "{motion:?} jumped {delta} levels on stopping");
                }
                if step >= 50 {
                    assert!(
                        delta <= 1.,
                        "{motion:?} continued shimmering by {delta} levels"
                    );
                }
                last = row;
            }
        }
        Ok(())
    })();
    view.destroy(&mut gpu);
    buffers.destroy(&mut gpu);
    result
}
