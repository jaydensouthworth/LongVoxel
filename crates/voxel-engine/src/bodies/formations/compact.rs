//! Find the visible facets of a dense articulated crowd before shading.
//! Use welded positions from the ordinary shadow pass, the colour
//! target's actual four sample positions, and the same pose functions.
//! Only the bitset for this frame is used. There's no motion estimate.
use super::*;
use std::collections::HashMap;
// A fixed number of adjacent quads (no face-order changes). Weld matching
// points within each block. Materials need not be stored in the key pass.
pub(super) struct Span {
    start:u32,
    address:u32,
    groups:u32,
}

pub(super) fn pack(m:&Model,table:&mut Vec<u32>,limit:u64)->Vec<Span>{
    if table.is_empty() {return vec![];}
    let [_,images,vertices,indices]=m.buffers();
    let verts:&[[u32;4]]=bytemuck::cast_slice(vertices);
    let ix:&[u32]=bytemuck::cast_slice(indices);
    let bounds=m.sections.iter().map(|s|s[1].clone())
        .chain(m.sections.is_empty().then(||0..m.fine_start()))
        .chain(m.sections.is_empty().then(||m.fine_start()..ix.len() as u32));
    let head=(images.len()+vertices.len()+indices.len())/4+table.len()-verts.len();
    let mut data=Vec::new();
    let mut out=vec![];
    let mut weld=HashMap::new();
    for range in bounds{
        if range.is_empty() || range.len()%6!=0{continue;}
        let base=range.start;
        let mut start=base;
        let pos=data.len();
        let mut meta=vec![];
        while start<range.end{
            let mut q=0;
            let mut points=[0;64];
            let mut corners=[0u32;32];
            weld.clear();
            let joint=(verts[ix[start as usize] as usize][3]>>16)&255;
            while q<32 && start+6*q<range.end && weld.len()<=60{
                let j=(start+6*q) as usize;
                let a=ix[j];
                if a%4!=0||ix[j..j+6]!=[a,a+1,a+2,a,a+2,a+3]{return vec![];}
                if (verts[a as usize][3]>>16)&255 !=joint {break;}
                for i in 0..4{
                    let [x,y,z,bits]=verts[(a+i) as usize];
                    if (bits>>16)&255!=joint{return vec![];}
                    let n=weld.len() as u32;
                    let r=*weld.entry([x,y,z]).or_insert_with(||{
                        points[n as usize]=a+i;
                        n
                    });
                    corners[q as usize]|=r<<(8*i);
                }
                q+=1;
            }
            let addr=(head+data.len()) as u32;
            data.extend_from_slice(&points[..weld.len()]);
            data.extend_from_slice(&corners[..q as usize]);
            meta.extend([addr,weld.len() as u32|q<<8|joint<<16,(start-base)/6,0]);
            start+=6*q;
        }
        if data.len()!=pos{
            out.push(Span{start:base,address:(head+data.len()) as u32,groups:meta.len() as u32/4});
            data.append(&mut meta);
        }
    }
    if m.bytes()+4*(table.len()+data.len())>limit as usize{return vec![];}
    table.splice(table.len()-verts.len()..table.len()-verts.len(),data);
    out
}


const MAX_RECTS:u32=16384;
const Z_WORDS:u32=1<<19;
const PATTERN:u64=MAX_RECTS as u64*12;
const CMD:u32=5;

fn supported(gpu:&Gpu)->bool{
    let mut groups=vk::PhysicalDeviceSubgroupProperties::default();
    let mut props=vk::PhysicalDeviceProperties2::default().push_next(&mut groups);
    let features=unsafe {
        gpu.instance.get_physical_device_properties2(gpu.pdev,&mut props);
        gpu.instance.get_physical_device_features(gpu.pdev)
    };
    use vk::SubgroupFeatureFlags as F;
    groups.subgroup_size==32 && groups.supported_operations.contains(F::BALLOT|F::ARITHMETIC|F::SHUFFLE)
        && groups.supported_stages.contains(vk::ShaderStageFlags::COMPUTE)
        && features.geometry_shader!=0 && features.multi_draw_indirect!=0 && gpu.props.limits.max_draw_indirect_count>=65535
        && gpu.props.limits.sub_pixel_precision_bits>=8
}

#[derive(Default)]
pub(super) struct Storage{
    index:u64,
    words:u32,
}

impl Storage{
    pub(super) fn enabled(&self)->bool{self.words!=0}
    pub(super) fn reserve(gpu:&Gpu,start:u64,available:u64,capacity:usize)->(Self,u64){
        if capacity<1024 || available<PATTERN+8*Z_WORDS as u64|| !supported(gpu){
            return (Self::default(),start);
        }
        let words=(capacity as u64*224+Z_WORDS as u64).min((available-PATTERN)/8)&!7;
        (Self{index:start,words:words as u32},start+PATTERN+8*words)
    }
    pub(super) fn upload(&self,gpu:&mut Gpu,sun:&Buffer)->Result<()>{
        if self.words!=0{
            let indices:Vec<u16>=(0..MAX_RECTS).flat_map(|i|{
                let v=(i*4) as u16;
                [v,v+1,v+2,v,v+2,v+3]
            }).collect();
            gpu.upload_to_buffer(sun,self.index,bytemuck::cast_slice(&indices))?;
        }
        Ok(())
    }
    fn masks(&self,parity:usize)->u32{
        ((self.index+PATTERN)/4) as u32+parity as u32*self.words
    }
    pub(super) fn plan(&self,parity:usize,models:&mut [Resident]){
        if self.words==0{return;}
        let z=self.masks(parity);
        let mut ptr=z+Z_WORDS;
        let mut word=z;
        for m in models{
            let draws=&mut m.stream[parity];
            draws.clear();
            if m.words[1]==0{continue;}
            let start=(ptr,word);
            let mut add=|first:u32,count:u32,index:u32,shadow:u32,len:u32,stage:u8|{
                if count==0{return true;}
                let quads=len/6;
                if quads==0||quads>65535||count>65535||len%6!=0{return false;}
                let n=quads*count;
                let cmds=n.div_ceil(MAX_RECTS);
                let Some(next)=ptr.checked_add(cmds*CMD).and_then(|p|p.checked_add(n))else{return false;};
                if next>z+self.words || word+n.div_ceil(32)>z+Z_WORDS{return false;}
                let data=[quads,m.words[0]+index,m.words[1],ptr,first,count,word,ptr+cmds*CMD];
                let span=m.spans.binary_search_by_key(&index,|v|v.start)
                    .map_or([0,0],|i|[m.spans[i].address,m.spans[i].groups]);
                if stage!=0&&(span[1]==0||span[1]>4194304/count){return false;}
                draws.push(Batch{data,shadow,span,cmds,stage});
                ptr=next;
                word+=n.div_ceil(32);
                true
            };
            let r=m.ranges[parity];
            let n=r.fine[0];
            let mut ok=n==0||add(m.ranges[parity].first,n,m.fine_start,
                m.regular.map_or(m.fine_start,|p|p.shadow),m.count-m.fine_start,0);
            for s in m.slices[parity][1].iter().filter(|s|!s.fade){
                let mut shadow=s.indices.start;
                if let Ok(which)=m.sections.binary_search_by_key(&s.indices.start,|a|a[1].start){
                    if let Some(p)=m.points.get(which).filter(|_|m.sections[which][1]==s.indices){shadow=p.shadow;}
                }
                ok&=add(s.first,s.count,s.indices.start,shadow,s.indices.len() as u32,0);
                if !ok{break;}
            }
            if !ok{draws.clear();(ptr,word)=start;continue;}
            if !m.sections.is_empty()||m.spans.is_empty(){continue;}
            let plain=r.detail-r.assembled-r.refined;
            let [_,pair]=r.fine;
            let [_,cut]=r.regular;
            if !(add(r.first+r.refined,cut,0,0,m.fine_start,1)&&
                add(r.first+n,r.refined-n,m.fine_start,0,m.count-m.fine_start,2)&&
                add(r.first+r.refined+cut,plain-cut,0,0,m.fine_start,3)&&
                add(r.first+pair,r.refined-pair,0,0,m.fine_start,3)){
                draws.clear();
                (ptr,word)=start;
            }
        }
    }
}
pub(super) struct Batch{
    data:[u32;8],
    shadow:u32,
    span:[u32;2],
    pub(super) stage:u8,
    cmds:u32,
}
pub(super) struct Cull{
    detail:Vec<LightingPipelines>,
    mask:Option<vk::Pipeline>,
    keys:vk::Pipeline,
    clustered:Option<vk::Pipeline>,
    depth:vk::Pipeline,
    trim:vk::Pipeline,
}
impl Cull{
    pub(super) fn new(gpu:&Gpu,layout:vk::PipelineLayout,layer:&Layer,lit:impl Fn(Program)->Result<LightingPipelines>)->Result<Option<Self>>{
        if !supported(gpu){return Ok(None);}
        let detail=lit(Program::CrowdCompact)?;
        let depth=match BodyRenderer::compute(&gpu.compiler(),layer.underlay,crate::shaders::CROWD_Z,None){
            Ok(p)=>p,
            Err(e)=>{detail.destroy(&gpu.device);return Err(e);}
        };
        let trim=match BodyRenderer::compute(&gpu.compiler(),layout,crate::shaders::CROWD_TRIM,None){
            Ok(p)=>p,
            Err(e)=>{
                detail.destroy(&gpu.device);
                unsafe{gpu.device.destroy_pipeline(depth,None);}
                return Err(e);
            }
        };
        let keys=match BodyRenderer::raster(&gpu.compiler(),layout,COLOR,vk::Format::D32_SFLOAT,
                Program::CrowdKeys,None,SAMPLES){
            Ok(p)=>p,
            Err(e)=>{
                detail.destroy(&gpu.device);
                unsafe{gpu.device.destroy_pipeline(depth,None);gpu.device.destroy_pipeline(trim,None);}
                return Err(e);
            }
        };
        let mut pipes=Self{detail:vec![detail],depth,trim,keys,clustered:None,mask:None};
        if gpu.clusters.is_some(){
            let init=(||->Result<()>{
                let build=|p|BodyRenderer::raster(&gpu.compiler(),layout,COLOR,vk::Format::D32_SFLOAT,p,None,SAMPLES);
                pipes.clustered=Some(build(Program::CrowdCluster)?);
                pipes.mask=Some(build(Program::CrowdMask)?);
                for (refined,fade) in [(false,false),(true,true),(false,true)]{
                    pipes.detail.push(lit(Program::CrowdGather{refined,fade})?);
                }
                Ok(())
            })();
            if let Err(e)=init{pipes.destroy(&gpu.device);return Err(e);}
        }
        Ok(Some(pipes))
    }
    pub(super) fn destroy(self,d:&ash::Device){
        for p in self.detail{p.destroy(d);}
        unsafe{
            d.destroy_pipeline(self.keys,None);
            if let Some(p)=self.mask{d.destroy_pipeline(p,None);}
            if let Some(p)=self.clustered{d.destroy_pipeline(p,None);}
            d.destroy_pipeline(self.trim,None);
            d.destroy_pipeline(self.depth,None);
        }
    }
}

impl CrowdDraw{
    pub(super) fn cull(&self,d:&ash::Device,cb:vk::CommandBuffer,layout:vk::PipelineLayout,
            frame:vk::DescriptorSet,parity:usize,view:[f32;4])->bool{
        let (Some(layer),Some(cull))=(&self.layer,&self.pipelines.cull)else{return false;};
        let jobs=||self.models.iter().filter(|m|!m.stream[parity].is_empty());
        let Some(first)=jobs().next()else{return false;};
        let phase=self.staged[parity].load(std::sync::atomic::Ordering::Relaxed);
        let [w,h,x,y]=view;
        let extent=vk::Extent2D{width:w as u32,height:h as u32};
        let area=vk::Rect2D{offset:vk::Offset2D{x:x as i32,y:y as i32},extent};
        let z=self.storage.masks(parity);
        let compute=vk::PipelineBindPoint::COMPUTE;
        let graphics=vk::PipelineBindPoint::GRAPHICS;
        use vk::{AccessFlags2 as A,PipelineStageFlags2 as S};
        let flags=vk::BufferMemoryBarrier2::default()
            .src_stage_mask(S::COMPUTE_SHADER).src_access_mask(A::SHADER_STORAGE_WRITE)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED).dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .buffer(self.sun.raw).offset(4*z as u64).size(4*Z_WORDS as u64);
        let read=flags.dst_stage_mask(S::COMPUTE_SHADER).dst_access_mask(A::SHADER_STORAGE_READ|A::SHADER_STORAGE_WRITE);
        unsafe{
            if phase<3 {
            let mut bound=vk::Pipeline::null();
            // Reuse the visibility depth to reject hidden fragments in the
            // colour pass. Bias it away from the eye so the selected face
            // survives rounding differences between the two vertex paths.
            let z=0.999987;
                d.cmd_set_viewport(cb,0,&[vk::Viewport{x,y,width:w,height:h,min_depth:0.,max_depth:z}]);
            for stage in 0..4{
            for m in jobs(){
                if !m.stream[parity].iter().any(|p|p.stage==stage){continue;}
                d.cmd_bind_descriptor_sets(cb,graphics,layout,1,&[m.set],&[]);
                let params=m.params(if m.sections.is_empty(){(parity*self.stride/16) as u32}else{self.offset[parity]});
                d.cmd_push_constants(cb,layout,STAGES,16,bytemuck::bytes_of(&params));
                d.cmd_push_constants(cb,layout,STAGES,80,bytemuck::bytes_of(&m.rig[parity]));
                d.cmd_bind_vertex_buffers(cb,0,&[m.buffer.raw],&[m.vertex_offset]);
                d.cmd_bind_index_buffer(cb,m.buffer.raw,m.index_offset,vk::IndexType::UINT32);
                for b in &m.stream[parity]{
                    if b.stage!=stage{continue;}
                    let clustered=cull.clustered.is_some() && b.span[1]>0 && b.span[1].checked_mul(b.data[5]).is_some_and(|n|n<=4194304);
                    let pipe=if stage>=2{cull.mask.unwrap()}else if clustered{cull.clustered.unwrap()}else{cull.keys};
                    if pipe!=bound{d.cmd_bind_pipeline(cb,graphics,pipe);bound=pipe;}
                    if clustered{
                        let mut params=b.data;
                        params[7]=b.span[0];
                        params[3]=u32::from(stage==2);
                        d.cmd_push_constants(cb,layout,STAGES,96,bytemuck::bytes_of(&params));
                        self.clusters.as_ref().unwrap().cmd_draw_mesh_tasks(cb,b.span[1],params[5],1);
                    }else{
                        d.cmd_push_constants(cb,layout,STAGES,96,bytemuck::bytes_of(&b.data));
                        d.cmd_draw_indexed(cb,6*b.data[0],b.data[5],b.shadow,0,b.data[4]);
                    }
                }
            }
            }
            layer.finish(d,cb);
            if phase==2 { self.staged[parity].store(3,std::sync::atomic::Ordering::Relaxed);return true; }
            }
            d.cmd_fill_buffer(cb,self.sun.raw,flags.offset,flags.size,0);
            let reset=read.src_stage_mask(S::ALL_TRANSFER).src_access_mask(A::TRANSFER_WRITE);
            d.cmd_pipeline_barrier2(cb,&vk::DependencyInfo::default().buffer_memory_barriers(&[reset]));
            d.cmd_bind_pipeline(cb,compute,cull.depth);
            d.cmd_bind_descriptor_sets(cb,compute,layer.underlay,0,&[frame,first.set,layer.set],&[]);
            d.cmd_dispatch(cb,extent.width.div_ceil(16),extent.height.div_ceil(8),1);
            d.cmd_pipeline_barrier2(cb,&vk::DependencyInfo::default().buffer_memory_barriers(&[read]));
            d.cmd_bind_pipeline(cb,compute,cull.trim);
            for m in jobs(){
                for b in &m.stream[parity]{
                    d.cmd_push_constants(cb,layout,STAGES,96,bytemuck::bytes_of(&b.data));
                    d.cmd_dispatch(cb,b.cmds,1,1);
                }
            }
            let b=flags.dst_stage_mask(S::VERTEX_SHADER|S::DRAW_INDIRECT)
               .dst_access_mask(A::SHADER_STORAGE_READ|A::INDIRECT_COMMAND_READ).size(4*self.storage.words as u64);
            d.cmd_pipeline_barrier2(cb,&vk::DependencyInfo::default().buffer_memory_barriers(&[b]));
        }
        layer.start(d,cb,area,true);
        true
    }

    pub(super) fn emit(&self,d:&ash::Device,cb:vk::CommandBuffer,layout:vk::PipelineLayout,
            parity:usize,m:&Resident,lit:bool,stage:u8){
        let pipe=self.pipelines.cull.as_ref().unwrap();
        unsafe{
            d.cmd_bind_pipeline(cb,vk::PipelineBindPoint::GRAPHICS,pipe.detail[stage as usize].get(lit));
            d.cmd_bind_index_buffer(cb,self.sun.raw,self.storage.index,vk::IndexType::UINT16);
            for b in &m.stream[parity]{
                if b.stage!=stage{continue;}
                d.cmd_push_constants(cb,layout,STAGES,96,bytemuck::bytes_of(&b.data));
                d.cmd_draw_indexed_indirect(cb,self.sun.raw,4*b.data[3] as u64,b.cmds,4*CMD);
            }
        }
    }
}
