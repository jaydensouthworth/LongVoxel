//! Cloud lighting on the graphics queue. A bake is part of a frame, so
//! the volume and its sampler stay alive across edits and in-flight frames.
use super::{Buffer, Gpu, Image, MemoryLocation, Result, TraceRenderer};
use crate::effects::{
    cloud_cells, cloud_directions, cloud_puffs, Cloud, CLOUD_GRID, MAX_CLOUDS, PUFFS,
};
use ash::vk;
use bytemuck::{Pod, Zeroable};

const X: u32 = CLOUD_GRID[0];
const Y: u32 = CLOUD_GRID[1];
const Z: u32 = CLOUD_GRID[2];
const CELLS: u64 = (X * Y * Z) as u64;
const COLUMNS: u64 = (X * Z) as u64;
const SLOTS: u64 = MAX_CLOUDS as u64;
const _: () = assert!(X == 96 && Y == 40 && Z == 96 && SLOTS == 2 && PUFFS == 8);

// std430 Clouds in cloud.comp. One slot per cloud for density and
// packed output. Intermediate distance and shadow work is shared.
const OUTPUT: u64 =
    std::mem::size_of::<Params>() as u64 * SLOTS + 4 * ((SLOTS + 1) * CELLS + 2 * COLUMNS);
const BYTES: u64 = OUTPUT + 4 * CELLS * SLOTS;

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Params {
    puffs: [[f32; 4]; PUFFS],
    vertical: [[f32; 4]; 2],
    shape: [f32; 4],
    cells: [u32; 4],
    step: [f32; 4],
    overhead: [f32; 4],
}
const _: () = assert!(std::mem::size_of::<Params>() == 224);

impl Params {
    fn new(c: &Cloud, sun: [f32; 3]) -> Self {
        let mut p = Self::zeroed();
        for (i, ([x, y, z], rh, rv)) in cloud_puffs(c).into_iter().enumerate() {
            p.puffs[i] = [x, y, z, rh];
            p.vertical[i / 4][i % 4] = rv;
        }
        let radius = c.radius_m;
        p.shape = [radius, c.cell_m, 0.055 * radius, 0.2 * radius];
        let [x, y, z] = cloud_cells(c);
        p.cells = [x as u32, y as u32, z as u32, 0];
        let (sun, high) = cloud_directions(sun);
        let step = |d: [f32; 3]| [d[0] * c.cell_m, d[1] * c.cell_m, d[2] * c.cell_m, 0.];
        p.step = step(sun);
        p.overhead = step(high);
        p
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Shape {
    radius: f32,
    height: f32,
    cell: f32,
    seed: u32,
}

impl From<&Cloud> for Shape {
    fn from(c: &Cloud) -> Self {
        Self {
            radius: c.radius_m,
            height: c.height_m,
            cell: c.cell_m,
            seed: c.seed,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Work {
    None,
    Shape,
    Relight,
}

#[derive(Default)]
pub(super) struct State {
    requested: [Option<Cloud>; MAX_CLOUDS],
    baked: [Option<(Shape, [f32; 3])>; MAX_CLOUDS],
}

impl State {
    pub(super) fn set(&mut self, clouds: &[Cloud]) -> bool {
        let mut changed = false;
        for (i, slot) in self.requested.iter_mut().enumerate() {
            if slot.as_ref() != clouds.get(i) {
                *slot = clouds.get(i).cloned();
                changed = true;
            }
        }
        changed
    }

    fn needed(&self, sun: [f32; 3]) -> [Work; MAX_CLOUDS] {
        std::array::from_fn(|i| {
            let Some(c) = self.requested[i].as_ref() else {
                return Work::None;
            };
            match self.baked[i] {
                Some((shape, dir)) if shape == Shape::from(c) => {
                    if dir == sun {
                        Work::None
                    } else {
                        Work::Relight
                    }
                }
                _ => Work::Shape,
            }
        })
    }
}

pub(super) fn resources(gpu: &mut Gpu) -> Result<(Image, Buffer)> {
    let volume = gpu.create_volume_rgba8(
        "clouds",
        [X * MAX_CLOUDS as u32, Y, Z],
        &vec![0u8; (4 * CELLS * SLOTS) as usize],
    )?;
    let work = gpu.create_buffer(
        "cloud-work",
        BYTES,
        vk::BufferUsageFlags::TRANSFER_DST
            | vk::BufferUsageFlags::TRANSFER_SRC
            | vk::BufferUsageFlags::STORAGE_BUFFER,
        MemoryLocation::GpuOnly,
    );
    match work {
        Ok(buffer) => Ok((volume, buffer)),
        Err(e) => {
            gpu.destroy_image(volume);
            Err(e)
        }
    }
}

impl TraceRenderer {
    // No-op frames record no commands.
    pub(super) unsafe fn record_clouds(
        &mut self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        parity: usize,
    ) {
        use vk::{AccessFlags2 as A, PipelineStageFlags2 as S};
        let sun = self.env.sun_dir.to_array();
        let work = self.cloud_bake.needed(sun);
        if work == [Work::None; MAX_CLOUDS] {
            return;
        }
        let mut params = [Params::zeroed(); MAX_CLOUDS];
        for (i, c) in self.cloud_bake.requested.iter().enumerate() {
            if let Some(c) = c.as_ref() {
                params[i] = Params::new(c, sun);
            }
        }
        let scratch = self.cloud_work.raw;
        let sampled = self.cloud_volume.raw;
        let range = vk::ImageSubresourceRange::default()
            .aspect_mask(vk::ImageAspectFlags::COLOR)
            .level_count(1)
            .layer_count(1);
        let layers = vk::ImageSubresourceLayers::default()
            .aspect_mask(vk::ImageAspectFlags::COLOR)
            .layer_count(1);
        let rw = A::SHADER_STORAGE_READ | A::SHADER_STORAGE_WRITE;
        let barrier = |src, from, dst, to| {
            let b = vk::BufferMemoryBarrier2::default()
                .buffer(scratch)
                .offset(0)
                .size(vk::WHOLE_SIZE)
                .src_stage_mask(src)
                .src_access_mask(from)
                .dst_stage_mask(dst)
                .dst_access_mask(to)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED);
            d.cmd_pipeline_barrier2(
                cb,
                &vk::DependencyInfo::default().buffer_memory_barriers(std::slice::from_ref(&b)),
            );
        };
        // Previous frames may still be reading density or copying texels.
        barrier(
            S::ALL_TRANSFER | S::COMPUTE_SHADER,
            A::TRANSFER_READ | A::TRANSFER_WRITE | rw,
            S::ALL_TRANSFER | S::COMPUTE_SHADER,
            A::TRANSFER_WRITE | rw,
        );
        d.cmd_update_buffer(cb, scratch, 0, bytemuck::cast_slice(&params));
        barrier(S::ALL_TRANSFER, A::TRANSFER_WRITE, S::COMPUTE_SHADER, rw);
        d.cmd_bind_descriptor_sets(
            cb,
            vk::PipelineBindPoint::COMPUTE,
            self.pipeline_layout,
            0,
            &[self.dsets[parity]],
            &[],
        );
        d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.pipelines.cloud);
        let mut copies = [vk::BufferImageCopy::default(); MAX_CLOUDS];
        let mut count = 0;
        for (i, task) in work.into_iter().enumerate() {
            if task == Work::None {
                continue;
            }
            let [x, y, z, _] = params[i].cells;
            let dispatch = |pass: u32, w: u32, h: u32, depth: u32| {
                d.cmd_push_constants(
                    cb,
                    self.pipeline_layout,
                    vk::ShaderStageFlags::COMPUTE,
                    0,
                    bytemuck::cast_slice(&[i as u32, pass]),
                );
                d.cmd_dispatch(cb, w.div_ceil(8), h.div_ceil(8), depth);
            };
            let next = || barrier(S::COMPUTE_SHADER, rw, S::COMPUTE_SHADER, rw);
            if count != 0 {
                next();
            }
            if task == Work::Shape {
                dispatch(0, X, Y, Z);
                for pass in 1..=3 {
                    next();
                    dispatch(pass, x, y, z);
                }
            } else {
                dispatch(4, x, y, z);
            }
            for pass in 5..=7 {
                next();
                dispatch(pass, x, z, 1);
            }
            copies[count] = vk::BufferImageCopy::default()
                .buffer_offset(OUTPUT + i as u64 * CELLS * 4)
                .image_subresource(layers)
                .image_offset(vk::Offset3D {
                    x: i as i32 * X as i32,
                    y: 0,
                    z: 0,
                })
                .image_extent(vk::Extent3D {
                    width: X,
                    height: Y,
                    depth: Z,
                });
            count += 1;
            let c = self.cloud_bake.requested[i].as_ref().expect("active cloud");
            self.cloud_bake.baked[i] = Some((Shape::from(c), sun));
        }
        let transition = |src, from, old, dst, to, new| {
            let b = vk::ImageMemoryBarrier2::default()
                .image(sampled)
                .subresource_range(range)
                .old_layout(old)
                .new_layout(new)
                .src_stage_mask(src)
                .src_access_mask(from)
                .dst_stage_mask(dst)
                .dst_access_mask(to)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED);
            d.cmd_pipeline_barrier2(
                cb,
                &vk::DependencyInfo::default().image_memory_barriers(std::slice::from_ref(&b)),
            );
        };
        let sample = vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL;
        let transfer = vk::ImageLayout::TRANSFER_DST_OPTIMAL;
        barrier(
            S::COMPUTE_SHADER,
            A::SHADER_STORAGE_WRITE,
            S::ALL_TRANSFER,
            A::TRANSFER_READ,
        );
        transition(
            S::ALL_COMMANDS,
            A::SHADER_SAMPLED_READ | A::TRANSFER_WRITE,
            sample,
            S::ALL_TRANSFER,
            A::TRANSFER_WRITE,
            transfer,
        );
        d.cmd_copy_buffer_to_image(cb, scratch, sampled, transfer, &copies[..count]);
        transition(
            S::ALL_TRANSFER,
            A::TRANSFER_WRITE,
            transfer,
            S::ALL_COMMANDS,
            A::SHADER_SAMPLED_READ,
            sample,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::super::Environment;
    use super::*;
    use crate::effects::{Effects, Emitter};
    use Work::{None as Unchanged, Relight, Shape as Bake};

    fn alpine() -> Cloud {
        Cloud {
            base: [29568., 1302.656402432388, 30458.],
            radius_m: 170.,
            height_m: 95.,
            color: [0.86, 0.87, 0.9],
            cell_m: 5.,
            sun_through: 0.22,
            veil_per_m: 0.004,
            seed: 7,
        }
    }

    #[test]
    fn dirty_work_is_per_slot_and_compares_against_the_last_submitted_frame() {
        let mut state = State::default();
        let mut cs = [alpine(), alpine()];
        let sun = [0., 1., 0.];
        assert!(!state.set(&[]));
        assert!(state.set(&cs));
        assert!(!state.set(&cs));
        assert_eq!(state.needed(sun), [Bake; 2]);
        state.baked = [Some((Shape::from(&cs[0]), sun)); 2];
        cs[0].color = [0.3; 3];
        cs[0].base = [2e6, 10., -2e6];
        cs[0].sun_through = 0.6;
        cs[1].veil_per_m *= 0.5;
        assert!(state.set(&cs));
        assert_eq!(state.needed(sun), [Unchanged; 2]);
        cs[1].height_m += 10.;
        assert!(state.set(&cs));
        assert_eq!(state.needed(sun), [Unchanged, Bake]);
        assert_eq!(state.needed([1., 0., 0.]), [Relight, Bake]);
        state.set(&[]);
        state.set(&[alpine(), alpine()]);
        assert_eq!(state.needed(sun), [Unchanged; 2]);
    }

    // Check the exact packed texels sent to the image. A difference in
    // empty-space distances can make rays tunnel through the silhouette.
    fn check_volume(
        gpu: &mut Gpu,
        view: &mut TraceRenderer,
        read: &Buffer,
        effects: &Effects,
        expected: [Work; MAX_CLOUDS],
    ) -> Result<()> {
        view.set_effects(gpu, effects)?;
        let sun = view.env.sun_dir.to_array();
        assert_eq!(view.cloud_bake.needed(sun), expected);
        gpu.one_shot(|d, cb| unsafe {
            view.record_clouds(d, cb, 0);
            let copy = vk::BufferCopy::default()
                .src_offset(OUTPUT)
                .size(BYTES - OUTPUT);
            d.cmd_copy_buffer(cb, view.cloud_work.raw, read.raw, &[copy]);
        })?;
        assert_eq!(view.cloud_bake.needed(sun), [Unchanged; 2]);
        let reference = effects.cloud_volume(sun);
        let packed = read.mapped_slice().unwrap();
        let stride = X as usize * 4;
        for slot in 0..effects.clouds.len().min(MAX_CLOUDS) {
            let mut max = [0; 4];
            let mut changed = [0; 4];
            for row in 0..(Y * Z) as usize {
                let to = (row * MAX_CLOUDS + slot) * stride;
                let from = (slot * (Y * Z) as usize + row) * stride;
                for byte in 0..stride {
                    let delta = reference.rgba[to + byte].abs_diff(packed[from + byte]);
                    let channel = byte % 4;
                    max[channel] = max[channel].max(delta);
                    changed[channel] += u32::from(delta != 0);
                }
            }
            eprintln!("cloud {slot} {expected:?} changed bytes {changed:?} peak {max:?}");
            assert_eq!(max[2], 0, "distance field");
            assert!(
                max.iter().all(|&v| v <= 1),
                "density/light rounding: {max:?}"
            );
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires Vulkan and the shared GPU measurement slot"]
    fn cloud_bakes_and_relights_match_the_cpu_volume_without_changing_the_sampler() -> Result<()> {
        let mut gpu = Gpu::new(false)?;
        let mut view = TraceRenderer::new(&mut gpu, 64, 64)?;
        let read = gpu.create_buffer(
            "cloud-readback",
            BYTES - OUTPUT,
            vk::BufferUsageFlags::TRANSFER_DST,
            MemoryLocation::GpuToCpu,
        )?;
        let mut effects = Effects::default();
        let image = view.cloud_volume.raw;
        view.set_effects(&mut gpu, &effects)?;
        assert_eq!(view.clouds.n[0], 0.);
        effects.clouds.push(alpine());
        check_volume(&mut gpu, &mut view, &read, &effects, [Bake, Unchanged])?;
        effects.emitters.push(Emitter::at(0, [0.; 3]));
        for x in 1..16 {
            effects.emitters[0].pos[0] = x as f64;
            effects.clouds[0].base[0] = -2e6 + x as f64;
            view.set_effects(&mut gpu, &effects)?;
            assert_eq!(
                view.cloud_bake.needed(view.env.sun_dir.to_array()),
                [Unchanged; 2]
            );
        }
        view.set_environment(Environment::with_sun_angles(5., 12.));
        effects.clouds.push(Cloud {
            radius_m: 8.,
            height_m: 5.,
            cell_m: 1.,
            seed: 19,
            ..alpine()
        });
        check_volume(&mut gpu, &mut view, &read, &effects, [Relight, Bake])?;
        view.set_environment(Environment::with_sun_angles(-150., -24.));
        check_volume(&mut gpu, &mut view, &read, &effects, [Relight; 2])?;
        effects.clouds[0].seed = 12;
        effects.clouds[1].cell_m = 0.15;
        check_volume(&mut gpu, &mut view, &read, &effects, [Bake; 2])?;
        effects.clouds[0].radius_m = 1.;
        effects.clouds[0].height_m = 1.;
        check_volume(&mut gpu, &mut view, &read, &effects, [Bake, Unchanged])?;
        view.set_effects(&mut gpu, &Effects::default())?;
        assert_eq!(view.clouds.n[0], 0.);
        check_volume(&mut gpu, &mut view, &read, &effects, [Unchanged; 2])?;
        assert_eq!(view.cloud_volume.raw, image);
        assert_eq!(view.clouds.n[0], 2.);
        gpu.destroy_buffer(read);
        view.destroy(&mut gpu);
        Ok(())
    }
}
