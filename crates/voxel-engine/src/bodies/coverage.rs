//! Multisample the articulated geometry laid over the temporally resolved
//! scene. The world and ordinary voxel bodies keep their native targets.
use crate::gpu::{Gpu, Image};
use anyhow::Result;
use ash::vk;

pub(super) const COLOR: vk::Format = vk::Format::R8G8B8A8_UNORM;
pub(super) const SAMPLES: vk::SampleCountFlags = vk::SampleCountFlags::TYPE_4;

struct Attachment {
    name: &'static str,
    format: vk::Format,
    usage: vk::ImageUsageFlags,
    aspect: vk::ImageAspectFlags,
    layout: vk::ImageLayout,
}
const COLOUR: Attachment = Attachment {
    name: "crowd-colour",
    format: COLOR,
    usage: vk::ImageUsageFlags::COLOR_ATTACHMENT,
    aspect: vk::ImageAspectFlags::COLOR,
    layout: vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
};
const DEPTH: Attachment = Attachment {
    name: "crowd-depth",
    format: vk::Format::D32_SFLOAT,
    usage: vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT,
    aspect: vk::ImageAspectFlags::DEPTH,
    layout: vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL,
};

impl Attachment {
    fn usage(&self) -> vk::ImageUsageFlags {
        self.usage | vk::ImageUsageFlags::SAMPLED
    }
    fn supported(&self, gpu: &Gpu) -> bool {
        unsafe {
            gpu.instance.get_physical_device_image_format_properties(
                gpu.pdev,
                self.format,
                vk::ImageType::TYPE_2D,
                vk::ImageTiling::OPTIMAL,
                self.usage(),
                vk::ImageCreateFlags::empty(),
            )
        }
        .is_ok_and(|p| p.sample_counts.contains(SAMPLES))
    }
    fn allocate(&self, gpu: &mut Gpu, area: vk::Extent2D) -> Result<Image> {
        gpu.create_image(
            self.name,
            vk::ImageType::TYPE_2D,
            vk::Extent3D {
                width: area.width,
                height: area.height,
                depth: 1,
            },
            self.format,
            self.usage(),
            self.aspect,
            SAMPLES,
        )
    }
    fn barrier(&self, image: &Image, start: bool) -> vk::ImageMemoryBarrier2<'static> {
        use vk::{AccessFlags2 as A, ImageLayout as L, PipelineStageFlags2 as S};
        let (stage, write, read) = if self.aspect == vk::ImageAspectFlags::DEPTH {
            (
                S::EARLY_FRAGMENT_TESTS | S::LATE_FRAGMENT_TESTS,
                A::DEPTH_STENCIL_ATTACHMENT_WRITE,
                A::DEPTH_STENCIL_ATTACHMENT_READ,
            )
        } else {
            (
                S::COLOR_ATTACHMENT_OUTPUT,
                A::COLOR_ATTACHMENT_WRITE,
                A::COLOR_ATTACHMENT_READ,
            )
        };
        let b = vk::ImageMemoryBarrier2::default()
            .image(image.raw)
            .subresource_range(
                vk::ImageSubresourceRange::default()
                    .level_count(1)
                    .layer_count(1)
                    .aspect_mask(self.aspect),
            );
        if start {
            b.src_stage_mask(stage | S::FRAGMENT_SHADER)
                .src_access_mask(write | A::SHADER_SAMPLED_READ)
                .old_layout(L::UNDEFINED)
                .dst_stage_mask(stage)
                .dst_access_mask(write | read)
                .new_layout(self.layout)
        } else {
            b.src_stage_mask(stage)
                .src_access_mask(write)
                .old_layout(self.layout)
                .dst_stage_mask(S::FRAGMENT_SHADER)
                .dst_access_mask(A::SHADER_SAMPLED_READ)
                .new_layout(L::SHADER_READ_ONLY_OPTIMAL)
        }
    }

    fn clear(&self, image: &Image) -> vk::RenderingAttachmentInfo<'static> {
        vk::RenderingAttachmentInfo::default()
            .image_view(image.view)
            .image_layout(self.layout)
            .load_op(vk::AttachmentLoadOp::CLEAR)
            .store_op(vk::AttachmentStoreOp::STORE)
            .clear_value(vk::ClearValue {
                color: vk::ClearColorValue { float32: [0.; 4] },
            })
    }
}

pub(super) struct Layer {
    color: Image,
    depth: Image,
    pool: vk::DescriptorPool,
    set_layout: vk::DescriptorSetLayout,
    set: vk::DescriptorSet,
    pub(super) layout: vk::PipelineLayout,
}

impl Layer {
    fn images(gpu: &mut Gpu, extent: vk::Extent2D) -> Result<(Image, Image)> {
        let color = COLOUR.allocate(gpu, extent)?;
        match DEPTH.allocate(gpu, extent) {
            Ok(depth) => Ok((color, depth)),
            Err(e) => {
                gpu.destroy_image(color);
                Err(e)
            }
        }
    }

    pub(super) fn new(gpu: &mut Gpu, target: &Image) -> Result<Option<Self>> {
        if !COLOUR.supported(gpu) || !DEPTH.supported(gpu) {
            return Ok(None);
        }
        let (color, depth) = Self::images(
            gpu,
            vk::Extent2D {
                width: target.width,
                height: target.height,
            },
        )?;
        let mut layer = Self {
            color,
            depth,
            pool: vk::DescriptorPool::null(),
            set_layout: vk::DescriptorSetLayout::null(),
            set: vk::DescriptorSet::null(),
            layout: vk::PipelineLayout::null(),
        };
        if let Err(e) = layer.descriptors(&gpu.device) {
            layer.destroy(gpu);
            return Err(e);
        }
        layer.update(&gpu.device);
        Ok(Some(layer))
    }

    fn descriptors(&mut self, d: &ash::Device) -> Result<()> {
        let ty = vk::DescriptorType::SAMPLED_IMAGE;
        let bindings = [0, 1].map(|i| {
            vk::DescriptorSetLayoutBinding::default()
                .binding(i)
                .descriptor_count(1)
                .descriptor_type(ty)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT)
        });
        let size = [vk::DescriptorPoolSize::default().ty(ty).descriptor_count(2)];
        unsafe {
            self.set_layout = d.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings),
                None,
            )?;
            let layouts = [self.set_layout];
            self.layout = d.create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default()
                    .set_layouts(&layouts)
                    .push_constant_ranges(&[vk::PushConstantRange {
                        stage_flags: vk::ShaderStageFlags::FRAGMENT,
                        offset: 0,
                        size: 20,
                    }]),
                None,
            )?;
            self.pool = d.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .max_sets(1)
                    .pool_sizes(&size),
                None,
            )?;
            self.set = d.allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default()
                    .descriptor_pool(self.pool)
                    .set_layouts(&layouts),
            )?[0];
        }
        Ok(())
    }

    fn update(&self, d: &ash::Device) {
        let images = [self.color.view, self.depth.view].map(|view| {
            vk::DescriptorImageInfo::default()
                .image_view(view)
                .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
        });
        let writes = [0, 1].map(|i| {
            vk::WriteDescriptorSet::default()
                .dst_set(self.set)
                .dst_binding(i as u32)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(&images[i..=i])
        });
        unsafe {
            d.update_descriptor_sets(&writes, &[]);
        }
    }

    pub(super) fn resize(&mut self, gpu: &mut Gpu, extent: vk::Extent2D) -> Result<()> {
        // During growth the new colour target can also serve the old
        // viewport. Release the old colour before allocating 4x depth.
        if extent.width >= self.color.width && extent.height >= self.color.height {
            let color = COLOUR.allocate(gpu, extent)?;
            gpu.destroy_image(std::mem::replace(&mut self.color, color));
            let depth = DEPTH.allocate(gpu, extent);
            if depth.is_err() {
                self.update(&gpu.device);
            }
            gpu.destroy_image(std::mem::replace(&mut self.depth, depth?));
            self.update(&gpu.device);
            return Ok(());
        }
        let (color, depth) = Self::images(gpu, extent)?;
        let old_color = std::mem::replace(&mut self.color, color);
        let old_depth = std::mem::replace(&mut self.depth, depth);
        self.update(&gpu.device);
        gpu.destroy_image(old_color);
        gpu.destroy_image(old_depth);
        Ok(())
    }

    fn transition(&self, d: &ash::Device, cb: vk::CommandBuffer, start: bool) {
        let barriers = [
            COLOUR.barrier(&self.color, start),
            DEPTH.barrier(&self.depth, start),
        ];
        unsafe {
            d.cmd_pipeline_barrier2(
                cb,
                &vk::DependencyInfo::default().image_memory_barriers(&barriers),
            );
        }
    }

    pub(super) fn begin(&self, d: &ash::Device, cb: vk::CommandBuffer, area: vk::Rect2D) {
        self.transition(d, cb, true);
        unsafe {
            d.cmd_begin_rendering(
                cb,
                &vk::RenderingInfo::default()
                    .render_area(area)
                    .layer_count(1)
                    .color_attachments(&[COLOUR.clear(&self.color)])
                    .depth_attachment(&DEPTH.clear(&self.depth)),
            );
            d.cmd_set_viewport(
                cb,
                0,
                &[vk::Viewport {
                    x: area.offset.x as f32,
                    y: area.offset.y as f32,
                    width: area.extent.width as f32,
                    height: area.extent.height as f32,
                    min_depth: 0.,
                    max_depth: 1.,
                }],
            );
            d.cmd_set_scissor(cb, 0, &[area]);
        }
    }

    pub(super) fn finish(&self, d: &ash::Device, cb: vk::CommandBuffer) {
        unsafe {
            d.cmd_end_rendering(cb);
        }
        self.transition(d, cb, false);
    }

    pub(super) fn overlay(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        resolve: vk::Pipeline,
        area: [f32; 4],
        span: f32,
    ) {
        let graphics = vk::PipelineBindPoint::GRAPHICS;
        unsafe {
            d.cmd_bind_pipeline(cb, graphics, resolve);
            d.cmd_bind_descriptor_sets(cb, graphics, self.layout, 0, &[self.set], &[]);
            let [w, h, x, y] = area;
            let window = [x, y, x + w - 1., y + h - 1., span / h];
            d.cmd_push_constants(
                cb,
                self.layout,
                vk::ShaderStageFlags::FRAGMENT,
                0,
                bytemuck::bytes_of(&window),
            );
            d.cmd_draw(cb, 3, 1, 0, 0);
        }
    }

    pub(super) fn destroy(self, gpu: &mut Gpu) {
        unsafe {
            gpu.device.destroy_descriptor_pool(self.pool, None);
            gpu.device.destroy_pipeline_layout(self.layout, None);
            gpu.device
                .destroy_descriptor_set_layout(self.set_layout, None);
        }
        gpu.destroy_image(self.color);
        gpu.destroy_image(self.depth);
    }
}
