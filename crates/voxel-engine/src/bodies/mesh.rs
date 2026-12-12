//! Meshes share the frame descriptors, viewport and depth attachment of
//! the moving voxel pass. Only scenes using triangles allocate these resources.
use super::{BodyRenderer, LightingPipelines, Program, STAGES};
mod rays;
mod sun;
use crate::{
    gpu::{Buffer, Gpu},
    mesh::{Batch, Frame, Geometry, Joint, Vertex},
};
use anyhow::{ensure, Context, Result};
use ash::vk;
use gpu_allocator::MemoryLocation;
use std::mem::{offset_of, size_of};
use sun::SunMap;

pub(super) fn attributes() -> [vk::VertexInputAttributeDescription; 4] {
    use vk::Format as F;
    let fields = [
        (offset_of!(Vertex, position), F::R32G32B32_SFLOAT),
        (offset_of!(Vertex, albedo), F::R32G32B32_SFLOAT),
        (offset_of!(Vertex, joints), F::R16G16B16A16_UINT),
        (offset_of!(Vertex, weights), F::R32G32B32A32_SFLOAT),
    ];
    std::array::from_fn(|i| {
        vk::VertexInputAttributeDescription::default()
            .location(i as u32)
            .binding(0)
            .format(fields[i].1)
            .offset(fields[i].0 as u32)
    })
}

struct Range {
    vertices: u64,
    indices: u64,
    count: u32,
    joints: u32,
    ray: rays::Shape,
}
// All colour pipelines are built together. An unsuccessful swapchain
// change leaves the previous set intact. Only the sun map is format-free.
struct Surfaces {
    character: LightingPipelines,
    early: LightingPipelines,
    voxels: LightingPipelines,
    ground: vk::Pipeline,
}

impl Surfaces {
    fn new(
        gpu: &Gpu,
        layout: vk::PipelineLayout,
        format: vk::Format,
        depth: vk::Format,
    ) -> Result<Self> {
        let lit = |program| BodyRenderer::draw_pipeline(gpu, layout, format, depth, program);
        let character = lit(Program::Mesh)?;
        let voxels = match lit(Program::MeshReceiver) {
            Ok(p) => p,
            Err(e) => {
                character.destroy(&gpu.device);
                return Err(e);
            }
        };
        let ground = match BodyRenderer::surface(gpu, layout, format, depth, Program::Ground, None)
        {
            Ok(p) => p,
            Err(e) => {
                character.destroy(&gpu.device);
                voxels.destroy(&gpu.device);
                return Err(e);
            }
        };
        let early = match lit(Program::MeshEarly) {
            Ok(p) => p,
            Err(e) => {
                character.destroy(&gpu.device);
                voxels.destroy(&gpu.device);
                unsafe {
                    gpu.device.destroy_pipeline(ground, None);
                }
                return Err(e);
            }
        };
        Ok(Self {
            character,
            early,
            voxels,
            ground,
        })
    }

    fn destroy(self, d: &ash::Device) {
        self.character.destroy(d);
        self.early.destroy(d);
        self.voxels.destroy(d);
        unsafe {
            d.destroy_pipeline(self.ground, None);
        }
    }
}

pub(super) struct MeshDraw {
    pub(super) rays: rays::Rays,
    pipeline: Surfaces,
    sun: SunMap,
    volumes: [[f32; 4]; 2],
    geometry: Buffer,
    palette: Buffer,
    capacity: usize,
    ranges: Vec<Range>,
    batches: [Vec<Batch>; 2],
}

fn write(buffer: &mut Buffer, offset: usize, bytes: &[u8]) -> Result<()> {
    buffer
        .mapped_slice_mut()
        .context("mesh buffer is not mapped")?
        .get_mut(offset..offset + bytes.len())
        .context("mesh upload exceeds buffer")?
        .copy_from_slice(bytes);
    Ok(())
}

impl MeshDraw {
    fn new(
        gpu: &mut Gpu,
        bodies: &BodyRenderer,
        meshes: &[&Geometry],
        joints: usize,
    ) -> Result<Self> {
        let capacity = joints
            .max(64)
            .checked_next_power_of_two()
            .context("mesh palette too large")?;
        let bytes = capacity
            .checked_mul(2 * size_of::<Joint>())
            .context("mesh palette size overflow")?;
        ensure!(
            bytes <= gpu.props.limits.max_storage_buffer_range as usize,
            "mesh joint palette exceeds device storage buffer range"
        );
        let mut ranges = Vec::with_capacity(meshes.len());
        let mut end = 0u64;
        for mesh in meshes {
            mesh.validate()?;
            let vertices = end;
            let indices = vertices
                .checked_add(std::mem::size_of_val(&*mesh.vertices) as u64)
                .context("mesh size overflow")?;
            let size = std::mem::size_of_val(&*mesh.indices) as u64;
            end = indices
                .checked_add(size * 2)
                .context("mesh size overflow")?;
            ensure!(
                end <= u64::from(gpu.props.limits.max_storage_buffer_range),
                "mesh source exceeds device storage buffer range"
            );
            ensure!(
                mesh.vertices.len().div_ceil(128) <= 65535,
                "mesh exceeds device vertex dispatch range"
            );
            ranges.push(Range {
                vertices,
                indices,
                count: u32::try_from(mesh.indices.len())?,
                joints: mesh.joints as u32,
                ray: rays::Shape::new(mesh, vertices, indices + size)?,
            });
        }
        let mut geometry = gpu.create_buffer(
            "mesh-geometry",
            end,
            vk::BufferUsageFlags::VERTEX_BUFFER
                | vk::BufferUsageFlags::INDEX_BUFFER
                | rays::input_usage(gpu)
                | vk::BufferUsageFlags::STORAGE_BUFFER,
            MemoryLocation::CpuToGpu,
        )?;
        let result = (|| {
            for (mesh, range) in meshes.iter().zip(&ranges) {
                write(
                    &mut geometry,
                    range.vertices as usize,
                    bytemuck::cast_slice(&mesh.vertices),
                )?;
                write(
                    &mut geometry,
                    range.indices as usize,
                    bytemuck::cast_slice(&mesh.indices),
                )?;
                write(
                    &mut geometry,
                    range.indices as usize + std::mem::size_of_val(&*mesh.indices),
                    bytemuck::cast_slice(&range.ray.sorted(mesh)),
                )?;
            }
            gpu.create_buffer(
                "mesh-joints",
                bytes as u64,
                vk::BufferUsageFlags::STORAGE_BUFFER,
                MemoryLocation::CpuToGpu,
            )
        })();
        let palette = match result {
            Ok(p) => p,
            Err(e) => {
                gpu.destroy_buffer(geometry);
                return Err(e);
            }
        };
        let pipeline = match Surfaces::new(gpu, bodies.layout, bodies.format, bodies.depth.format) {
            Ok(p) => p,
            Err(e) => {
                gpu.destroy_buffer(palette);
                gpu.destroy_buffer(geometry);
                return Err(e);
            }
        };
        let sun = match SunMap::new(gpu, bodies) {
            Ok(map) => map,
            Err(e) => {
                pipeline.destroy(&gpu.device);
                gpu.destroy_buffer(palette);
                gpu.destroy_buffer(geometry);
                return Err(e);
            }
        };
        let rays = match rays::Rays::new(
            gpu,
            bodies.layout,
            &ranges,
            capacity,
            geometry.device_address,
        ) {
            Ok(rays) => rays,
            Err(e) => {
                sun.destroy(gpu);
                pipeline.destroy(&gpu.device);
                gpu.destroy_buffer(palette);
                gpu.destroy_buffer(geometry);
                return Err(e);
            }
        };
        Ok(Self {
            rays,
            sun,
            volumes: Default::default(),
            pipeline,
            geometry,
            palette,
            capacity,
            ranges,
            batches: Default::default(),
        })
    }

    fn upload(&mut self, parity: usize, frame: &Frame) -> Result<()> {
        self.batches[parity].clear();
        self.volumes[parity] = frame.shadow.map_or([0.; 4], |v| {
            [v.center[0], v.center[1], v.center[2], v.radius]
        });
        ensure!(
            self.volumes[parity].iter().all(|n| n.is_finite()) && self.volumes[parity][3] >= 0.,
            "invalid mesh shadow volume"
        );
        ensure!(
            frame.joints.len() <= self.capacity,
            "mesh joint palette is full"
        );
        for batch in &frame.batches {
            let range = self.ranges.get(batch.mesh).context("unknown mesh draw")?;
            let end = batch.first_joint as u64 + batch.count as u64 * range.joints as u64;
            ensure!(
                end <= frame.joints.len() as u64,
                "mesh draw exceeds supplied joint palette"
            );
        }
        self.rays.upload(parity, frame, &self.ranges)?;
        let offset = parity * self.capacity * size_of::<Joint>();
        write(
            &mut self.palette,
            offset,
            bytemuck::cast_slice(&frame.joints),
        )?;
        self.batches[parity].extend_from_slice(&frame.batches);
        Ok(())
    }

    pub(super) fn set_format(
        &mut self,
        gpu: &Gpu,
        layout: vk::PipelineLayout,
        format: vk::Format,
        depth: vk::Format,
    ) -> Result<()> {
        let surfaces = Surfaces::new(gpu, layout, format, depth)?;
        std::mem::replace(&mut self.pipeline, surfaces).destroy(&gpu.device);
        Ok(())
    }

    pub(super) fn receiver(
        &self,
        parity: usize,
        lights: bool,
        sun_up: bool,
    ) -> Option<(vk::Pipeline, [f32; 4])> {
        let volume = self.volumes[parity];
        (lights || (sun_up && volume[3] > 0.)).then(|| {
            (
                self.pipeline.voxels.get(lights),
                if sun_up { volume } else { [0.; 4] },
            )
        })
    }

    fn push(&self, parity: usize, pass: [f32; 4]) -> [u32; 16] {
        let mut push = [0u32; 16];
        push[..4].copy_from_slice(&pass.map(f32::to_bits));
        push[8..12].copy_from_slice(&self.volumes[parity].map(f32::to_bits));
        push
    }

    pub(super) fn cast(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        layout: vk::PipelineLayout,
        parity: usize,
        sun_up: bool,
    ) {
        self.sun.begin(d, cb);
        if sun_up && self.volumes[parity][3] > 0. {
            let mut push = self.push(parity, [0.; 4]);
            push[6] = 1;
            self.draw(d, cb, layout, parity, self.sun.depth, push);
        }
        self.sun.finish(d, cb);
    }

    pub(super) fn ground(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        layout: vk::PipelineLayout,
        parity: usize,
        pass: [f32; 4],
        sun_up: bool,
    ) {
        if !sun_up || self.volumes[parity][3] <= 0. {
            return;
        }
        let push = self.push(parity, pass);
        unsafe {
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::GRAPHICS, self.pipeline.ground);
            d.cmd_push_constants(cb, layout, STAGES, 0, bytemuck::bytes_of(&push));
            d.cmd_draw(cb, 36, 1, 0, 0);
        }
    }

    pub(super) fn record(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        bodies: &BodyRenderer,
        parity: usize,
        pass: [f32; 4],
        keep_depth: bool,
    ) {
        let mut push = self.push(parity, pass);
        push[7] = bodies.bounds_count[parity];
        push[12] = (parity * super::bounds::CAPACITY) as u32;
        push[13] = (parity * super::MAX_BODIES) as u32;
        push[14..16].copy_from_slice(&self.rays.params(parity));
        self.draw(
            d,
            cb,
            bodies.layout,
            parity,
            if keep_depth {
                &self.pipeline.character
            } else {
                &self.pipeline.early
            }
            .get(bodies.point_lights[parity]),
            push,
        );
    }

    fn draw(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        layout: vk::PipelineLayout,
        parity: usize,
        pipeline: vk::Pipeline,
        mut push: [u32; 16],
    ) {
        unsafe {
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::GRAPHICS, pipeline);
            for batch in &self.batches[parity] {
                let range = &self.ranges[batch.mesh];
                push[4] = batch.first_joint + (parity * self.capacity) as u32;
                push[5] = range.joints;
                d.cmd_push_constants(cb, layout, STAGES, 0, bytemuck::bytes_of(&push));
                d.cmd_bind_vertex_buffers(cb, 0, &[self.geometry.raw], &[range.vertices]);
                d.cmd_bind_index_buffer(
                    cb,
                    self.geometry.raw,
                    range.indices,
                    vk::IndexType::UINT32,
                );
                d.cmd_draw_indexed(cb, range.count, batch.count, 0, 0, 0);
            }
        }
    }

    pub(super) fn destroy(self, gpu: &mut Gpu) {
        self.rays.destroy(gpu);
        self.sun.destroy(gpu);
        self.pipeline.destroy(&gpu.device);
        gpu.destroy_buffer(self.palette);
        gpu.destroy_buffer(self.geometry);
    }
}

impl BodyRenderer {
    /// Install immutable geometry, reserving palettes for two frames in
    /// flight. This is a load operation. Replacing the set waits for earlier
    /// commands before retiring the old geometry.
    pub fn set_meshes(&mut self, gpu: &mut Gpu, meshes: &[&Geometry], joints: usize) -> Result<()> {
        if self.meshes.is_none() && meshes.is_empty() {
            return Ok(());
        }
        let next = (!meshes.is_empty())
            .then(|| MeshDraw::new(gpu, self, meshes, joints))
            .transpose()?;
        if let Err(e) = unsafe { gpu.device.device_wait_idle() } {
            if let Some(draw) = next {
                draw.destroy(gpu);
            }
            return Err(e.into());
        }
        // Keep the unused binding valid after removal as well.
        let buffers = next.as_ref().map_or([self.models.raw; 4], |draw| {
            [
                draw.palette.raw,
                draw.geometry.raw,
                draw.rays.scratch.raw,
                draw.rays.top.raw,
            ]
        });
        let infos = buffers.map(|buffer| {
            [vk::DescriptorBufferInfo::default()
                .buffer(buffer)
                .range(vk::WHOLE_SIZE)]
        });
        let writes = std::array::from_fn::<_, 4, _>(|i| {
            vk::WriteDescriptorSet::default()
                .dst_set(self.set)
                .dst_binding([6, 8, 9, 10][i])
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&infos[i])
        });
        unsafe {
            gpu.device.update_descriptor_sets(&writes, &[]);
        }
        if let Some(draw) = &next {
            let image = [vk::DescriptorImageInfo::default()
                .sampler(draw.sun.sampler)
                .image_view(draw.sun.image.view)
                .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
            let depth = vk::WriteDescriptorSet::default()
                .dst_set(self.set)
                .dst_binding(7)
                .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                .image_info(&image);
            unsafe {
                gpu.device.update_descriptor_sets(&[depth], &[]);
            }
        }
        if let Some(old) = std::mem::replace(&mut self.meshes, next) {
            old.destroy(gpu);
        }
        Ok(())
    }

    pub fn joint_capacity(&self) -> usize {
        self.meshes.as_ref().map_or(0, |m| m.capacity)
    }

    /// Upload after the fence for this frame parity has completed.
    pub fn upload_meshes(&mut self, parity: usize, frame: &Frame) -> Result<()> {
        ensure!(parity < 2, "invalid mesh frame parity");
        if let Some(meshes) = &mut self.meshes {
            meshes.upload(parity, frame)?;
        } else {
            ensure!(
                frame.batches.is_empty(),
                "mesh geometry must be installed before drawing"
            );
        }
        Ok(())
    }

    pub(crate) fn has_meshes(&self, parity: usize) -> bool {
        self.meshes
            .as_ref()
            .is_some_and(|mesh| !mesh.batches[parity].is_empty())
    }

    /// Call after successfully submitting this slot's frame to the render
    /// queue, before recording the next frame. Omitting this safely disables
    /// reuse of the previous frame's triangle acceleration structure.
    pub fn mesh_frame_submitted(&mut self, parity: usize) {
        if let Some(mesh) = &mut self.meshes {
            mesh.rays.submitted(parity);
        }
    }
}
