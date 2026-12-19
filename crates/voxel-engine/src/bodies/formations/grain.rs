//! An object-space, periodic lattice. Four independent channels share
//! trilinear interpolation in the texture unit. The sampling footprint
//! and grain directions are still derived from the animated surface.
use super::*;
use crate::gpu::Image;

pub(super) struct Grain {
    image: Image,
    sampler: vk::Sampler,
}

impl Grain {
    pub(super) fn new(gpu: &mut Gpu) -> Result<Self> {
        let n=crate::crowd::GRAIN_SIDE;
        let mut state=0x6a09e667u32;
        let data:Vec<u8>=(0..4*n*n*n).map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state>>24) as u8
        }).collect();
        let image=gpu.create_volume_rgba8("surface-fibres",[n;3],&data)?;
        let info=vk::SamplerCreateInfo::default()
            .min_filter(vk::Filter::LINEAR)
            .mag_filter(vk::Filter::LINEAR)
            .address_mode_u(vk::SamplerAddressMode::REPEAT)
            .address_mode_v(vk::SamplerAddressMode::REPEAT)
            .address_mode_w(vk::SamplerAddressMode::REPEAT);
        match unsafe{gpu.device.create_sampler(&info,None)} {
            Ok(sampler)=>Ok(Self{image,sampler}),
            Err(e)=>{gpu.destroy_image(image);Err(e.into())}
        }
    }
    pub(super) fn bind(&self,d:&ash::Device,set:vk::DescriptorSet) {
        let info=[vk::DescriptorImageInfo::default()
            .sampler(self.sampler)
            .image_view(self.image.view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
        let write=[vk::WriteDescriptorSet::default()
            .dst_set(set).dst_binding(11)
            .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
            .image_info(&info)];
        unsafe{d.update_descriptor_sets(&write,&[]);}
    }
    pub(super) fn destroy(self,gpu:&mut Gpu){
        unsafe{gpu.device.destroy_sampler(self.sampler,None);}
        gpu.destroy_image(self.image);
    }
}
