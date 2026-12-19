//! Reusable RGBA overlay artwork. A picture appears in painter's order
//! in the ordinary overlay draw. Its pixels are shared across layers and
//! instances. Only the renderer knows about addresses and flight slots.
use super::{Overlay, Quad};
use crate::gpu::{Buffer, Gpu};
use anyhow::{Result, ensure};
use ash::vk;
use glam::Vec2;
use gpu_allocator::MemoryLocation;
use std::{collections::HashMap, sync::Arc};

/// An immutable image in display colour, stored top row first.
#[derive(Clone)]
pub struct Sprite {
    size: [u32; 2],
    pixels: Arc<[[u8; 4]]>,
}

impl Sprite {
    /// The RGB channels must already include alpha. A 50% white pixel
    /// is [128,128,128,128]. The renderer applies bilinear filtering.
    pub fn premultiplied(size: [u32;2], pixels: Vec<[u8;4]>) -> Result<Self> {
        let [w,h]=size;
        ensure!(w!=0 && h!=0 && w.checked_mul(h)==u32::try_from(pixels.len()).ok()
            && pixels.len() <= u32::MAX as usize, "invalid overlay image dimensions");
        ensure!(pixels.iter().all(|p| p[0].max(p[1]).max(p[2])<=p[3]),"overlay pixels exceed alpha");
        Ok(Self { size, pixels:pixels.into() })
    }

    pub fn size(&self)->[u32;2]{ self.size }

    // Both lookup tables keep the Arc alive, so even if the list and
    // the original image are dropped this identity cannot be recycled.
    fn id(&self)->usize{self.pixels.as_ptr() as usize}
}

impl Overlay {
    /// Place a bilinearly filtered sprite on a parallelogram. A white
    /// tint preserves its colours. Translucent tints fade the whole image.
    pub fn sprite(&mut self, image:&Sprite, origin:Vec2, across:Vec2, down:Vec2, tint:[u8;4]) {
        if tint[3]==0 || !origin.is_finite() || !across.is_finite() || !down.is_finite()
            || across.perp_dot(down)==0. { return; }
        self.pictures.push((self.quads.len(),image.clone()));
        self.quads.push(Quad{
            origin:origin.into(),across:across.into(),down:down.into(),color:tint,
            mask:[image.size[0],image.size[1],0,0],kind:1
        });
    }
}

type Offsets=HashMap<usize,(usize,Sprite)>;

#[derive(Default)]
pub(super) struct Bank {
    buffer: Option<Buffer>,
    resident: Offsets,
    next: Offsets,
}

impl Bank {
    fn plan(&mut self,pictures:&[(usize,Sprite)]) -> Result<usize> {
        self.next.clear();
        let mut bytes=0usize;
        for (_,image) in pictures {
            if let std::collections::hash_map::Entry::Vacant(pos)=self.next.entry(image.id()){
                pos.insert((bytes,image.clone()));
                bytes=bytes.checked_add(size_of_val(&image.pixels[..])).ok_or_else(||anyhow::anyhow!("overlay image bank too large"))?;
            }
        }
        Ok(bytes)
    }

    pub(super) fn prepare(&mut self,gpu:&mut Gpu, pictures:&[(usize,Sprite)],vertices:Option<&mut Buffer>)-> Result<()> {
        let bytes=self.plan(pictures)?;
        if bytes==0 {
            self.resident.clear();
            return Ok(());
        }
        if self.buffer.as_ref().is_none_or(|b|b.size<bytes as u64){
            let size=bytes.checked_next_power_of_two().unwrap_or(bytes);
            let buf=gpu.create_buffer("overlay artwork",size as u64,
                vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS|vk::BufferUsageFlags::STORAGE_BUFFER,MemoryLocation::CpuToGpu)?;
            if let Some(old)=self.buffer.replace(buf){gpu.destroy_buffer(old);}
            self.resident.clear();
        }
        let buf=self.buffer.as_mut().unwrap();
        let base=buf.device_address;
        let dst=buf.mapped_slice_mut().expect("mapped overlay pixels");
        for (&key,(offset,s)) in &self.next {
            if self.resident.get(&key).is_some_and(|r|r.0==*offset){continue;}
            let source:&[u8]=bytemuck::cast_slice(&*s.pixels);
            dst[*offset..*offset+source.len()].copy_from_slice(source);
        }
        let instances=vertices.unwrap().mapped_slice_mut().expect("mapped overlay instances");
        // No reads from the write-combined mapping. The last two words
        // contain just this slot's address, never saved by draw_layer.
        for (i,image) in pictures {
            let start=i*size_of::<Quad>()+std::mem::offset_of!(Quad,mask)+8;
            let address=base+self.next[&image.id()].0 as u64;
            instances[start..start+8].copy_from_slice(&address.to_le_bytes());
        }
        std::mem::swap(&mut self.resident,&mut self.next);
        self.next.clear();
        Ok(())
    }

    pub(super) fn destroy(self,gpu:&mut Gpu){
        if let Some(buf)=self.buffer{gpu.destroy_buffer(buf);}
    }
}

#[cfg(test)]
mod tests{
    use super::*;

    #[test]
    fn image_extent_and_colour_are_checked_before_upload(){
        for size in [[0,1],[1,0],[1,2],[u32::MAX,u32::MAX]] {
            assert!(Sprite::premultiplied(size,vec![[0;4]]).is_err());
        }
        assert!(Sprite::premultiplied([1;2],vec![[0,0,8,5]]).is_err());
    }

    #[test]
    fn nested_repeated_layers_have_correct_quad_indices_and_share_the_image(){
        let p=Sprite::premultiplied([3,2],vec![[99;4];6]).unwrap();
        let q=Sprite::premultiplied([1,2],vec![[0;4];2]).unwrap();
        let mut scene=Overlay::default();
        let mut panel=Overlay::default();
        panel.sprite(&p,Vec2::ZERO,Vec2::X,Vec2::Y,[255;4]);
        panel.sprite(&p,Vec2::ZERO,Vec2::X,Vec2::Y,[0;4]);
        panel.gradient(Vec2::ZERO,Vec2::ONE,[4;4],[5;4]);
        let mut book=Overlay::default();
        book.draw_layer(&panel);
        book.sprite(&q,Vec2::ONE,Vec2::Y,Vec2::X,[110;4]);
        for _ in 0..2{
            scene.rect(Vec2::ZERO,Vec2::ONE,[55;4]);
            scene.draw_layer(&book);
            scene.draw_layer(&panel);
            assert_eq!(scene.pictures.iter().map(|p|p.0).collect::<Vec<_>>(),[1,3,4]);
            let mut bank=Bank::default();
            assert_eq!(bank.plan(&scene.pictures).unwrap(),32);
            assert_eq!(bank.next[&q.id()].0,24);
            assert_eq!(scene.quads[4].mask,[3,2,0,0]);
            scene.clear();
            assert!(scene.pictures.is_empty());
        }
    }
}
