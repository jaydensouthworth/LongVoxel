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
            b.src_stage_mask(stage | S::FRAGMENT_SHADER | S::COMPUTE_SHADER)
                .src_access_mask(write | A::SHADER_SAMPLED_READ)
                .old_layout(L::UNDEFINED)
                .dst_stage_mask(stage)
                .dst_access_mask(write | read)
                .new_layout(self.layout)
        } else {
            b.src_stage_mask(stage)
                .src_access_mask(write)
                .old_layout(self.layout)
                .dst_stage_mask(S::FRAGMENT_SHADER | S::COMPUTE_SHADER)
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
    // Cache of the first terrain-tested sample. Only large crowds can
    // amortise a screen-sized dispatch over the taps in crease().
    receivers: Option<Image>,
    contact: vk::Pipeline,
    color: Image,
    depth: Image,
    pool: vk::DescriptorPool,
    set_layout: vk::DescriptorSetLayout,
    pub(super) set: vk::DescriptorSet,
    pub(super) underlay: vk::PipelineLayout,
    pub(super) layout: vk::PipelineLayout,
}

impl Layer {
    fn scratch(gpu:&mut Gpu,extent:vk::Extent2D)->Result<Image>{
        gpu.create_storage_image("crowd-early",extent.width,extent.height,
            vk::Format::R32_SFLOAT,vk::ImageUsageFlags::STORAGE|vk::ImageUsageFlags::SAMPLED)
    }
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

    pub(super) fn new(gpu: &mut Gpu, target: &Image, base: [vk::DescriptorSetLayout; 2], cache:bool) -> Result<Option<Self>> {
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
            receivers: None,
            contact: vk::Pipeline::null(),
            color,
            depth,
            pool: vk::DescriptorPool::null(),
            set_layout: vk::DescriptorSetLayout::null(),
            set: vk::DescriptorSet::null(),
            underlay: vk::PipelineLayout::null(),
            layout: vk::PipelineLayout::null(),
        };
        if let Err(e) = layer.descriptors(&gpu.device, base) {
            layer.destroy(gpu);
            return Err(e);
        }
        if cache {
            let extent = vk::Extent2D { width: target.width, height: target.height };
            // This cache is optional. Under memory pressure use the
            // exact same tests directly in the normal resolve.
            if let Ok(image)=Self::scratch(gpu,extent) {
                layer.receivers = Some(image);
                layer.contact=match super::BodyRenderer::compute(&gpu.compiler(),layer.layout,crate::shaders::CROWD_RECEIVERS,None){
                    Ok(p)=>p,
                    Err(e)=>{layer.destroy(gpu);return Err(e);}
                };
            }
        }
        layer.update(&gpu.device);
        Ok(Some(layer))
    }

    fn descriptors(&mut self, d: &ash::Device, base: [vk::DescriptorSetLayout; 2]) -> Result<()> {
        let ty = vk::DescriptorType::SAMPLED_IMAGE;
        let bindings = [0, 1, 2, 3].map(|i| {
            vk::DescriptorSetLayoutBinding::default()
                .binding(i)
                .descriptor_count(1)
                .descriptor_type(if i==3{vk::DescriptorType::STORAGE_IMAGE}else{ty})
                .stage_flags(vk::ShaderStageFlags::FRAGMENT | vk::ShaderStageFlags::COMPUTE)
        });
        let size = [vk::DescriptorPoolSize::default().ty(ty).descriptor_count(3),vk::DescriptorPoolSize::default().ty(vk::DescriptorType::STORAGE_IMAGE).descriptor_count(1)];
        unsafe {
            self.set_layout = d.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings),
                None,
            )?;
            // Keep sets zero and one compatible with a normal body pass.
            // Ground projections can then read the finished coverage layer.
            self.underlay = d.create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default()
                    .set_layouts(&[base[0], base[1], self.set_layout])
                    .push_constant_ranges(&[vk::PushConstantRange::default()
                        .stage_flags(super::STAGES).size(128)]),
                None,
            )?;
            let layouts = [self.set_layout];
            self.layout = d.create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default()
                    .set_layouts(&layouts)
                    .push_constant_ranges(&[vk::PushConstantRange {
                        stage_flags: vk::ShaderStageFlags::FRAGMENT|vk::ShaderStageFlags::COMPUTE,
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
        let cached=self.receivers.as_ref().map_or(vk::ImageView::null(),|img|img.view);
        let mut images = [self.color.view, self.depth.view,cached,cached].map(|view| {
            vk::DescriptorImageInfo::default()
                .image_view(view)
                .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
        });
        images[3].image_layout=vk::ImageLayout::GENERAL;
        let writes = [0, 1,2,3].map(|i| {
            vk::WriteDescriptorSet::default()
                .dst_set(self.set)
                .dst_binding(i as u32)
                .descriptor_type(if i==3{vk::DescriptorType::STORAGE_IMAGE}else{vk::DescriptorType::SAMPLED_IMAGE})
                .image_info(&images[i..=i])
        });
        unsafe {
            let n=if self.receivers.is_some(){4}else{2};
            d.update_descriptor_sets(&writes[..n], &[]);
        }
    }

    pub(super) fn resize(&mut self, gpu: &mut Gpu, extent: vk::Extent2D) -> Result<()> {
        if self.receivers.is_some() {
            // The main layer may temporarily keep its old extent if
            // growth fails. Its old viewport must still fit the cache.
            let desired=vk::Extent2D{
                width: extent.width.max(self.color.width),
                height: extent.height.max(self.color.height),
            };
            if self.receivers.as_ref().is_some_and(|cache|
                cache.width < desired.width || cache.height < desired.height) {
                let cache=Self::scratch(gpu,desired)?;
                let old=self.receivers.replace(cache).unwrap();
                self.update(&gpu.device);
                gpu.destroy_image(old);
            }
        }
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
        self.start(d,cb,area,false);
    }

    pub(super) fn start(&self,d:&ash::Device,cb:vk::CommandBuffer,area:vk::Rect2D,keep:bool) {
        let mut depth=DEPTH.clear(&self.depth);
        if keep{
            let barriers=[COLOUR.barrier(&self.color,true),DEPTH.barrier(&self.depth,true).old_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
            unsafe{d.cmd_pipeline_barrier2(cb,&vk::DependencyInfo::default().image_memory_barriers(&barriers));}
            depth=depth.load_op(vk::AttachmentLoadOp::LOAD);
        }else{self.transition(d, cb, true);}
        unsafe {
            d.cmd_begin_rendering(
                cb,
                &vk::RenderingInfo::default()
                    .render_area(area)
                    .layer_count(1)
                    .color_attachments(&[COLOUR.clear(&self.color)])
                    .depth_attachment(&depth),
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

    pub(super) fn has_cache(&self) -> bool {self.receivers.is_some()}

    pub(super) fn prepare_depth(&self,d:&ash::Device,cb:vk::CommandBuffer,area:[f32;4]){
        use vk::{AccessFlags2 as A,ImageLayout as L,PipelineStageFlags2 as S};
        let Some(receivers)=&self.receivers else{return;};
        let range=vk::ImageSubresourceRange::default().aspect_mask(vk::ImageAspectFlags::COLOR)
          .level_count(1).layer_count(1);
        let b=vk::ImageMemoryBarrier2::default().image(receivers.raw).subresource_range(range);
        let start=b.src_stage_mask(S::COMPUTE_SHADER|S::FRAGMENT_SHADER)
           .src_access_mask(A::SHADER_SAMPLED_READ|A::SHADER_STORAGE_WRITE)
           .old_layout(L::UNDEFINED).new_layout(L::GENERAL)
           .dst_stage_mask(S::COMPUTE_SHADER).dst_access_mask(A::SHADER_STORAGE_WRITE);
        let stop=b.src_stage_mask(S::COMPUTE_SHADER).src_access_mask(A::SHADER_STORAGE_WRITE)
           .old_layout(L::GENERAL).new_layout(L::SHADER_READ_ONLY_OPTIMAL)
           .dst_stage_mask(S::FRAGMENT_SHADER).dst_access_mask(A::SHADER_SAMPLED_READ);
        let cp=vk::PipelineBindPoint::COMPUTE;
        unsafe{
            d.cmd_pipeline_barrier2(cb,&vk::DependencyInfo::default().image_memory_barriers(&[start]));
            d.cmd_bind_pipeline(cb,cp,self.contact);
            d.cmd_bind_descriptor_sets(cb,cp,self.layout,0,&[self.set],&[]);
            d.cmd_push_constants(cb,self.layout,vk::ShaderStageFlags::FRAGMENT|vk::ShaderStageFlags::COMPUTE,0,bytemuck::bytes_of(&area));
            d.cmd_dispatch(cb,(area[0]as u32).div_ceil(16),(area[1]as u32).div_ceil(8),1);
            d.cmd_pipeline_barrier2(cb,&vk::DependencyInfo::default().image_memory_barriers(&[stop]));
        }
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
                vk::ShaderStageFlags::FRAGMENT|vk::ShaderStageFlags::COMPUTE,
                0,
                bytemuck::bytes_of(&window),
            );
            d.cmd_draw(cb, 3, 1, 0, 0);
        }
    }

    pub(super) fn destroy(self, gpu: &mut Gpu) {
        unsafe {
            gpu.device.destroy_descriptor_pool(self.pool, None);
            gpu.device.destroy_pipeline_layout(self.underlay, None);
            gpu.device.destroy_pipeline_layout(self.layout, None);
            gpu.device
                .destroy_descriptor_set_layout(self.set_layout, None);
        }
        unsafe{gpu.device.destroy_pipeline(self.contact,None);}
        if let Some(img)=self.receivers{gpu.destroy_image(img);}
        gpu.destroy_image(self.color);
        gpu.destroy_image(self.depth);
    }
}
