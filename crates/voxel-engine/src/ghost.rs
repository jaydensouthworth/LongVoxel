//! Preview an uncommitted voxel stamp in the viewport. Only the editor
//! allocates a pipeline. Keep one packed volume per in-flight fence slot.
//! Pointer movement changes push constants and never changes the world tree.
use crate::{
    gpu::{Buffer, Gpu},
    screen::{Pass, Mode},
    place::VoxelModel,
    shaders,
};
use anyhow::{ensure, Result};
use ash::vk;
use glam::{DQuat, DVec3};
use gpu_allocator::MemoryLocation;
use std::sync::{Arc, Weak};

const COLORS: usize = 256;
const BRICK: usize = 4;
pub const PREVIEW_LIMIT: usize = 8 << 20;

pub struct Volume {
    size: [u32; 3],
    pivot: DVec3,
    data: Arc<Vec<u32>>,
}
impl Volume {
    /// Palette values are linear RGB. Frame changes to the camera, grid,
    /// orientation and scale reuse this data.
    pub fn new(model: &VoxelModel, color: impl Fn(u8) -> [f32; 3]) -> Option<Self> {
        let voxels = model.voxels();
        let grid = model.grid();
        if voxels.is_empty()
            || voxels.len() > PREVIEW_LIMIT
            || grid.size.into_iter().any(|n| n == 0 || n > 2048)
        {
            return None;
        }
        let [w, h, d] = grid.size.map(|n| n as usize);
        let [nx, ny, nz] = [w, h, d].map(|n| n.div_ceil(BRICK));
        let base = COLORS + voxels.len().div_ceil(4);
        let mut data = vec![0u32; base + (nx * ny * nz).div_ceil(32)];
        for (i, out) in data[..COLORS].iter_mut().enumerate().skip(1) {
            let [r, g, b] = color(i as u8).map(|n| (n.max(0.).sqrt() * 255.).round() as u8);
            *out = u32::from_le_bytes([r, g, b, 255]);
        }
        // A single bit skips an empty 4x4x4 region. Rows in the material
        // stream are tightly packed, including grids with odd dimensions.
        bytemuck::cast_slice_mut(&mut data[COLORS..base])[..voxels.len()].copy_from_slice(voxels);
        for (y_z, row) in voxels.chunks_exact(w).enumerate() {
            let offset = nx * ((y_z % h) / BRICK + ny * ((y_z / h) / BRICK));
            for (x, cells) in row.chunks(BRICK).enumerate() {
                if cells.iter().any(|&v| v != 0) {
                    let n = x + offset;
                    data[base + n / 32] |= 1u32 << (n % 32);
                }
            }
        }
        Some(Self {
            size: grid.size,
            pivot: grid.pivot.into(),
            data: Arc::new(data),
        })
    }

    /// Rebase the eye in double precision before passing the local ray
    /// origin to the fragment shader, even thousands of kilometres out.
    pub fn at(&self, eye: DVec3, at: DVec3, rotation: DQuat, voxel_m: f64) -> Option<Instance<'_>> {
        let inverse = rotation.conjugate().normalize();
        let origin = inverse * (eye - at) / voxel_m + self.pivot;
        let unit = voxel_m as f32;
        if unit <= 0. || !unit.is_finite() || !origin.is_finite() || !origin.as_vec3().is_finite() {
            return None;
        }
        Some(Instance {
            volume: self,
            origin: origin.as_vec3().to_array(),
            inverse: inverse.as_quat().to_array(),
            unit,
        })
    }
}

pub struct Instance<'a> {
    volume: &'a Volume,
    origin: [f32; 3],
    inverse: [f32; 4],
    unit: f32,
}

#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
struct Push {
    display: [f32; 4],
    origin: [f32; 3],
    unit: f32,
    inverse: [f32; 4],
    size: [u32; 3],
    bodies: u32,
}

#[derive(Clone, Copy)]
pub struct Draw {
    slot: usize,
    push: Push,
}

struct Slot {
    set: vk::DescriptorSet,
    buffer: Option<Buffer>,
    volume: Weak<Vec<u32>>,
}

pub struct Renderer {
    pass: Pass,
    layout: vk::DescriptorSetLayout,
    pool: vk::DescriptorPool,
    slots: Vec<Slot>,
}
impl Renderer {
    pub fn new(
        gpu: &Gpu,
        frame: vk::DescriptorSetLayout,
        gas: vk::DescriptorSetLayout,
        format: vk::Format,
        slots: usize,
    ) -> Result<Self> {
        ensure!(slots > 0, "need a frame slot for preview data");
        let d = &gpu.device;
        let storage = vk::DescriptorType::STORAGE_BUFFER;
        let bindings = [vk::DescriptorSetLayoutBinding::default()
            .binding(0)
            .descriptor_type(storage)
            .descriptor_count(1)
            .stage_flags(vk::ShaderStageFlags::FRAGMENT)];
        let counts = [vk::DescriptorPoolSize {
            ty: storage,
            descriptor_count: slots as u32,
        }];
        unsafe {
            let layout = d.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings),
                None,
            )?;
            let mut pool = vk::DescriptorPool::null();
            let preview = (|| -> Result<Self> {
                pool = d.create_descriptor_pool(
                    &vk::DescriptorPoolCreateInfo::default()
                        .max_sets(slots as u32)
                        .pool_sizes(&counts),
                    None,
                )?;
                let sets = d.allocate_descriptor_sets(
                    &vk::DescriptorSetAllocateInfo::default()
                        .descriptor_pool(pool)
                        .set_layouts(&vec![layout; slots]),
                )?;
                let pass = Pass::new::<Push>(
                    gpu,
                    &[frame, gas, layout],
                    format,
                    shaders::GHOST_FRAG,
                    Mode::Over,
                )?;
                let slots = sets
                    .into_iter()
                    .map(|set| Slot {
                        set,
                        buffer: None,
                        volume: Weak::new(),
                    })
                    .collect();
                Ok(Self {
                    pass,
                    layout,
                    pool,
                    slots,
                })
            })();
            if preview.is_err() {
                d.destroy_descriptor_pool(pool, None);
                d.destroy_descriptor_set_layout(layout, None);
            }
            preview
        }
    }

    /// Release large uploads when their source has gone away. The caller
    /// has finished this slot, while the other can still be on the GPU.
    pub fn reclaim(&mut self, gpu: &mut Gpu, slot: usize) {
        let s = &mut self.slots[slot];
        if s.volume.strong_count() == 0 && s.buffer.as_ref().is_some_and(|b| b.size > 256 << 10) {
            gpu.destroy_buffer(s.buffer.take().unwrap());
            s.volume = Weak::new();
        }
    }

    /// Call after the fence for this slot. Descriptors never point at a
    /// buffer used for concurrent writes, including during rapid reimports.
    pub fn prepare(&mut self, gpu: &mut Gpu, slot: usize, instance: Instance<'_>) -> Result<Draw> {
        let s = &mut self.slots[slot];
        let data = &instance.volume.data;
        if s.volume.as_ptr() != Arc::as_ptr(data) {
            let bytes = bytemuck::cast_slice(data);
            let len = bytes.len() as u64;
            if s.buffer.as_ref().is_none_or(|b| b.size < len) {
                let new = gpu.create_buffer(
                    "voxel preview",
                    len.next_multiple_of(65536),
                    vk::BufferUsageFlags::STORAGE_BUFFER,
                    MemoryLocation::CpuToGpu,
                )?;
                if let Some(previous) = s.buffer.replace(new) {
                    gpu.destroy_buffer(previous);
                }
            }
            let b = s.buffer.as_mut().unwrap();
            b.mapped_slice_mut().unwrap()[..bytes.len()].copy_from_slice(bytes);
            let info = [vk::DescriptorBufferInfo::default()
                .buffer(b.raw)
                .offset(0)
                .range(len)];
            let writes = [vk::WriteDescriptorSet::default()
                .dst_set(s.set)
                .dst_binding(0)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&info)];
            unsafe {
                gpu.device.update_descriptor_sets(&writes, &[]);
            }
            s.volume = Arc::downgrade(data);
        }
        Ok(Draw {
            slot,
            push: Push {
                display: [0.; 4],
                origin: instance.origin,
                unit: instance.unit,
                inverse: instance.inverse,
                size: instance.volume.size,
                bodies: 0,
            },
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        sets: [vk::DescriptorSet; 2],
        target: vk::ImageView,
        area: vk::Rect2D,
        bodies: bool,
        mut draw: Draw,
    ) {
        draw.push.display = [
            area.extent.width as f32,
            area.extent.height as f32,
            area.offset.x as f32,
            area.offset.y as f32,
        ];
        draw.push.bodies = u32::from(bodies);
        self.pass.draw(
            d,
            cb,
            &[sets[0], sets[1], self.slots[draw.slot].set],
            target,
            area,
            &draw.push,
        );
    }

    pub fn destroy(self, gpu: &mut Gpu) {
        self.pass.destroy(gpu);
        unsafe {
            gpu.device.destroy_descriptor_pool(self.pool, None);
            gpu.device.destroy_descriptor_set_layout(self.layout, None);
        }
        for slot in self.slots {
            if let Some(b) = slot.buffer {
                gpu.destroy_buffer(b);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn odd_grids_keep_palette_bytes_and_empty_bricks_disjoint() -> Result<()> {
        let model = VoxelModel::from_fn([13, 7, 33], 16, |x, y, z| {
            if x == 12 && y == 6 && z == 32 {
                207
            } else {
                0
            }
        });
        let ghost =
            Volume::new(&model, |i| if i == 207 { [1., 0.25, 0.] } else { [0.; 3] }).unwrap();
        let words = &ghost.data;
        assert_eq!(words[207], 0xff0080ff);
        let n = model.voxels().len();
        assert_eq!(
            bytemuck::cast_slice::<_, u8>(&words[COLORS..])[..n],
            *model.voxels()
        );
        let occ = &words[COLORS + n.div_ceil(4)..];
        assert_eq!(occ, [0, 0, 128]);
        let here = DVec3::new(2_000_000., 0., -2_000_000.);
        let eye = here + DVec3::new(1., 2., 3.);
        let inst = ghost.at(eye, here, DQuat::IDENTITY, 0.0625).unwrap();
        assert_eq!(inst.origin, [22.5, 32., 64.5]);
        Ok(())
    }
}
