use super::OverlayRenderer;
use crate::{gpu::Gpu, overlay::{Overlay, Sprite}};
use anyhow::Result;
use ash::vk;
use glam::{Vec2, vec2};
use gpu_allocator::MemoryLocation;

#[test]
#[ignore="requires a Vulkan device"]
fn retained_art_survives_reordering_and_independent_flight_slots() -> Result<()> {
    use vk::{PipelineStageFlags2 as S, AccessFlags2 as A, ImageLayout as L};
    let mut gpu = Gpu::new(false)?;
    const W:u32=60;
    const H:u32=16;
    let fmt=vk::Format::R8G8B8A8_UNORM;
    let target=gpu.create_storage_image("hud",W,H,fmt,
        vk::ImageUsageFlags::COLOR_ATTACHMENT|vk::ImageUsageFlags::TRANSFER_SRC)?;
    let read=gpu.create_buffer("hud pixels",u64::from(W*H*4),vk::BufferUsageFlags::TRANSFER_DST,MemoryLocation::GpuToCpu)?;
    let mut hud=OverlayRenderer::new(&gpu,fmt,2)?;
    let area=vk::Rect2D::default().extent(vk::Extent2D{width:W,height:H});
    let pixels=(||->Result<Vec<[u8;3]>>{
        let red=Sprite::premultiplied([1,1],vec![[255,0,0,255]])?;
        let blue=Sprite::premultiplied([2,1],vec![[0,0,255,255],[0;4]])?;
        let green=Sprite::premultiplied([W,H],vec![[0,255,0,255];(W*H)as usize])?;
        let mut a=Overlay::default();
        let fresh=|a:&mut Overlay,first:&Sprite,last:&Sprite|{
            a.clear();
            a.rect(Vec2::ZERO,vec2(60.,16.),[0,0,0,255]);
            a.sprite(first,Vec2::ZERO,Vec2::X*16.,Vec2::Y*16.,[255;4]);
            a.sprite(last,vec2(16.,0.),Vec2::X*33.,Vec2::Y*16.,[255;4]);
            a.gradient(vec2(49.,0.),vec2(11.,16.),[0,0,0,255],[0,0,160,255]);
        };
        let mut out=vec![];
        for front in [&red,&green,&red] {
            fresh(&mut a,front,&blue);
            hud.prepare(&mut gpu,0,&a)?;
            fresh(&mut a,&blue,front);
            hud.prepare(&mut gpu,1,&a)?;
            a.clear();
            for slot in [1,0]{
                gpu.one_shot(|d,cb| unsafe{
                    let transition=|from,to,src,dst,read,write|{
                        let barrier=vk::ImageMemoryBarrier2::default()
                            .image(target.raw)
                            .subresource_range(vk::ImageSubresourceRange::default()
                                .aspect_mask(vk::ImageAspectFlags::COLOR).level_count(1).layer_count(1))
                            .old_layout(from).new_layout(to)
                            .src_stage_mask(src).dst_stage_mask(dst)
                            .src_access_mask(read).dst_access_mask(write);
                        d.cmd_pipeline_barrier2(cb,&vk::DependencyInfo::default().image_memory_barriers(&[barrier]));
                    };
                    transition(L::UNDEFINED,L::COLOR_ATTACHMENT_OPTIMAL,S::NONE,S::COLOR_ATTACHMENT_OUTPUT,
                        A::NONE,A::COLOR_ATTACHMENT_READ|A::COLOR_ATTACHMENT_WRITE);
                    hud.record(d,cb,target.view,area,slot);
                    transition(L::COLOR_ATTACHMENT_OPTIMAL,L::TRANSFER_SRC_OPTIMAL,S::COLOR_ATTACHMENT_OUTPUT,S::COPY,
                        A::COLOR_ATTACHMENT_WRITE,A::TRANSFER_READ);
                    let sub=vk::ImageSubresourceLayers::default().aspect_mask(vk::ImageAspectFlags::COLOR).layer_count(1);
                    d.cmd_copy_image_to_buffer(cb,target.raw,L::TRANSFER_SRC_OPTIMAL,read.raw,&[
                        vk::BufferImageCopy::default().image_subresource(sub)
                            .image_extent(vk::Extent3D{width:W,height:H,depth:1})
                    ]);
                })?;
                for x in [2,17,32,47,55]{
                    let offset=(8*W+x) as usize*4;
                    out.push(read.mapped_slice().unwrap()[offset..offset+3].try_into().unwrap());
                }
            }
        }
        Ok(out)
    })();
    hud.destroy(&mut gpu);
    gpu.destroy_buffer(read);
    gpu.destroy_image(target);
    let pixels=pixels?;
    for (i,p) in pixels.chunks_exact(10).enumerate(){
        let solid=if i==1{[0,255,0]}else{[255,0,0]};
        assert_eq!(p[0],[0,0,255]);
        assert_eq!(&p[1..4],&[solid;3]);
        assert_eq!(p[5],solid);
        assert_eq!(p[6],[0,0,255]);
        assert!(p[7][2].abs_diff(128)<=1);
        assert_eq!(p[8],[0;3]);
        assert!(p[9][2].abs_diff(85)<=1);
    }
    Ok(())
}
