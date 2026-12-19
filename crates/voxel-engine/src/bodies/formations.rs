//! The rig and directional views stay in device-local memory. Two
//! independent ranges in the mapped instance stream match frame fences.
mod profile;
mod grain;
mod compact;
use super::coverage::{Layer, COLOR, SAMPLES};
use super::sun::SunMap;
use super::{BodyRenderer, LightingPipelines, Program, STAGES};
use crate::{
    crowd::{live_capacity, DrawUnit, Frame, MeshBound, Model, PartTransform, SunPoints},
    gpu::{Buffer, Gpu},
};
use anyhow::{ensure, Context, Result};
use ash::vk;
use gpu_allocator::MemoryLocation;
use std::mem::size_of;

/// (diagnostic, `o` of LV_CROWD_SKIP: pieces and surfaces are drawn in
/// the order they came, masked ones among the rest, as they were.)
fn kept_order() -> bool {
    static KEPT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *KEPT.get_or_init(|| std::env::var("LV_CROWD_SKIP").is_ok_and(|parts| parts.contains('o')))
}

// A full gl_SampleMask has the same coverage as an unwritten mask,
// but a shader that can change it inhibits early rejection on some
// GPUs. Use programmable masks for potential sight blockers.
struct CrowdPipelines {
    opaque: Option<LightingPipelines>,
    fade: LightingPipelines,
}

impl CrowdPipelines {
    fn get(&self, lit: bool, fade: bool) -> vk::Pipeline {
        match &self.opaque {
            Some(pass) if !fade => pass.get(lit),
            _ => self.fade.get(lit),
        }
    }

    fn destroy(self, d: &ash::Device) {
        if let Some(opaque) = self.opaque {
            opaque.destroy(d);
        }
        self.fade.destroy(d);
    }
}

struct Pipelines {
    detail: CrowdPipelines,
    window: Option<LightingPipelines>,
    distant: LightingPipelines,
    ground: vk::Pipeline,
    light: LightingPipelines,
    sample: Option<vk::Pipeline>,
    corners: Option<vk::Pipeline>,
    joints: Option<vk::Pipeline>,
    cull: Option<compact::Cull>,
    depth: Option<vk::Pipeline>,
    contact: Option<(vk::Pipeline, CrowdPipelines, vk::Pipeline)>,
    resolve: Option<vk::Pipeline>,
    cached: Option<vk::Pipeline>,
}

impl Pipelines {
    fn new(
        gpu: &Gpu,
        layout: vk::PipelineLayout,
        format: vk::Format,
        depth: vk::Format,
        refined: bool,
        layer: Option<&Layer>,
    ) -> Result<Self> {
        let (attachment, samples) = if layer.is_some() {
            (COLOR, SAMPLES)
        } else {
            (format, vk::SampleCountFlags::TYPE_1)
        };
        let lit = |program| {
            LightingPipelines::new(&gpu.device, |spec, lamps| {
                BodyRenderer::raster(
                    &gpu.compiler(),
                    layout,
                    attachment,
                    depth,
                    program,
                    Some((spec, lamps)),
                    samples,
                )
            })
        };
        let mesh = |refined| -> Result<CrowdPipelines> {
            // Only the coverage layer can discard terrain-hidden depth
            // after an early test. Direct draws share the scene attachment.
            let opaque = layer
                .is_some()
                .then(|| {
                    lit(Program::Crowd {
                        refined,
                        fade: false,
                    })
                })
                .transpose()?;
            let fade = match lit(Program::Crowd {
                refined,
                fade: true,
            }) {
                Ok(p) => p,
                Err(e) => {
                    if let Some(opaque) = opaque {
                        opaque.destroy(&gpu.device);
                    }
                    return Err(e);
                }
            };
            Ok(CrowdPipelines { opaque, fade })
        };
        let detail = mesh(false)?;
        let distant = match lit(Program::Distant) {
            Ok(p) => p,
            Err(error) => {
                detail.destroy(&gpu.device);
                return Err(error);
            }
        };
        let ground = match BodyRenderer::surface(
            &gpu.compiler(),
            layer.map_or(layout, |x| x.underlay),
            format,
            depth,
            Program::Footprint(layer.is_some()),
            None,
        ) {
            Ok(p) => p,
            Err(error) => {
                detail.destroy(&gpu.device);
                distant.destroy(&gpu.device);
                return Err(error);
            }
        };
        let light = match LightingPipelines::new(&gpu.device, |spec, _| {
            BodyRenderer::compute(&gpu.compiler(), layout, crate::shaders::CROWD_LIGHT, Some(spec))
        }) {
            Ok(p) => p,
            Err(error) => {
                detail.destroy(&gpu.device);
                distant.destroy(&gpu.device);
                unsafe {
                    gpu.device.destroy_pipeline(ground, None);
                }
                return Err(error);
            }
        };
        let mut out = Self {
            detail,
            window: None,
            distant,
            ground,
            light,
            sample: None,
            corners: None,
            joints: None,
            cull: None,
            contact: None,
            depth: None,
            resolve: None,
            cached: None,
        };
        if let Some(layer) = layer {
            match lit(Program::CrowdWindow) {
                Ok(p) => out.window = Some(p),
                Err(e) => {
                    out.destroy(&gpu.device);
                    return Err(e);
                }
            }
            match BodyRenderer::compute(&gpu.compiler(), layout, crate::shaders::CROWD_DEPTH, None)
            {
                Ok(p) => out.depth = Some(p),
                Err(e) => {
                    out.destroy(&gpu.device);
                    return Err(e);
                }
            }
            match BodyRenderer::surface(
                &gpu.compiler(),
                layer.layout,
                format,
                depth,
                Program::Resolve,
                None,
            ) {
                Ok(p) => {
                    out.resolve = Some(p);
                    if layer.has_cache() {
                        match BodyRenderer::surface(&gpu.compiler(),layer.layout,format,depth,Program::ResolveCached,None){
                            Ok(p) => out.cached=Some(p),
                            Err(e)=>{out.destroy(&gpu.device);return Err(e);}
                        }
                    }
                }
                Err(e) => {
                    out.destroy(&gpu.device);
                    return Err(e);
                }
            }
        }
        if refined {
            if let Some(layer)=layer{
                match compact::Cull::new(gpu,layout,layer,lit){
                    Ok(p)=>out.cull=p,
                    Err(e)=>{out.destroy(&gpu.device);return Err(e);}
                }
            }
            match BodyRenderer::compute(&gpu.compiler(), layout, crate::shaders::CROWD_SAMPLE, None)
            {
                Ok(p) => out.sample = Some(p),
                Err(e) => {
                    out.destroy(&gpu.device);
                    return Err(e);
                }
            }
            match BodyRenderer::compute(&gpu.compiler(),layout,crate::shaders::CROWD_JOINTS,None) {
                Ok(p) => out.joints = Some(p),
                Err(e) => {
                    out.destroy(&gpu.device);
                    return Err(e);
                }
            }
            match BodyRenderer::compute(&gpu.compiler(),layout,crate::shaders::CROWD_CORNERS,None) {
                Ok(p) => out.corners = Some(p),
                Err(e) => {
                    out.destroy(&gpu.device);
                    return Err(e);
                }
            }
            let contact = (|| -> Result<_> {
                let cast = BodyRenderer::surface(
                    &gpu.compiler(),
                    layout,
                    format,
                    depth,
                    Program::CrowdCast,
                    None,
                )?;
                let receive = mesh(true)
                    .inspect_err(|_| unsafe { gpu.device.destroy_pipeline(cast, None) })?;
                let ground = BodyRenderer::surface(
                    &gpu.compiler(),
                    layer.map_or(layout, |x| x.underlay),
                    format,
                    depth,
                    Program::LiveGround(layer.is_some()),
                    None,
                );
                match ground {
                    Ok(ground) => Ok((cast, receive, ground)),
                    Err(e) => {
                        receive.destroy(&gpu.device);
                        unsafe {
                            gpu.device.destroy_pipeline(cast, None);
                        }
                        Err(e)
                    }
                }
            })();
            match contact {
                Ok(p) => out.contact = Some(p),
                Err(e) => {
                    out.destroy(&gpu.device);
                    return Err(e);
                }
            }
        }
        Ok(out)
    }

    fn destroy(self, d: &ash::Device) {
        self.detail.destroy(d);
        if let Some(p)=self.cull{p.destroy(d);}
        if let Some(p) = self.window { p.destroy(d); }
        self.distant.destroy(d);
        self.light.destroy(d);
        unsafe {
            d.destroy_pipeline(self.ground, None);
            if let Some(pass) = self.joints { d.destroy_pipeline(pass,None); }
            if let Some(pass) = self.corners { d.destroy_pipeline(pass,None); }
            if let Some(sample) = self.sample {
                d.destroy_pipeline(sample, None);
            }
            if let Some(depth) = self.depth {
                d.destroy_pipeline(depth, None);
            }
            if let Some(resolve)=self.cached {d.destroy_pipeline(resolve,None);}
            if let Some(resolve) = self.resolve {
                d.destroy_pipeline(resolve, None);
            }
            if let Some((cast, lit, ground)) = self.contact {
                d.destroy_pipeline(ground, None);
                d.destroy_pipeline(cast, None);
                lit.destroy(d);
            }
        }
    }
}

#[derive(Default, Clone, Copy)]
struct Range {
    first: u32,
    refined: u32,
    detail: u32,
    assembled: u32,
    distant: u32,
    fine: [u32; 2],
    casts: [u32; 3],
    regular: [u32; 2],
}

struct Slice {
    indices: std::ops::Range<u32>,
    first: u32,
    count: u32,
    fade: bool,
    layer: u8,
}
impl Slice {
    fn draw(&self, d: &ash::Device, cb: vk::CommandBuffer) {
        unsafe {
            d.cmd_draw_indexed(
                cb,
                self.indices.len() as u32,
                self.count,
                self.indices.start,
                0,
                self.first,
            )
        };
    }
}

// Each job tests 32 unique positions for a placed part and writes
// one visibility mask. Reuse the gap between poses and profiles.
// A full stream or oversized model takes the vertex shader fallback.
// 16-bit job index, with zero reserved. At most 65535 workgroups.
// A metre-spaced optical density grid, in a separate slot for each
// in-flight frame. Keep dimensions in sync with crowd_density.glsl.
const DENSITY_WORDS: u32 = 64 * 64 * 20;
const RAY_WORDS: u32 = 65536;
const PROBE_WORDS: u64 = 1 + 2 * 8 + 1; // lamp count, eight leaf/mask pairs, previous sun
// Visibility words for repeated joints and positions, separate from
// the scheduled component jobs. Each frame slot gets its own range.
const CORNER_WORDS:u32 = 524288;
const CORNER_BYTES:u64 = CORNER_WORDS as u64 * 4;
const RAY_BYTES: u64 = RAY_WORDS as u64 * 4;

struct RayJobs {
    begin: usize,
    first: u32,
    slot: u32,
    count: u32,
    limit: u32,
}

impl RayJobs {
    fn new(poses: usize, end: usize, spare: usize, slot: u64) -> Self {
        let begin = end - spare * 64;
        Self {
            begin,
            first: ((begin - poses) / 16) as u32,
            slot: (slot / 4) as u32,
            count: 0,
            limit: ((spare * 4) as u32).min(RAY_WORDS - 1),
        }
    }

    fn next(&self) -> u32 {
        self.first + self.count
    }

    fn schedule(&mut self, dst: &mut [u8], pose: u32, points: SunPoints) -> u32 {
        let waves = points.count.div_ceil(32);
        if self.count + waves > self.limit {
            return 0;
        }
        // The low 17 bits address the actor in either parity. Bit 31
        // remains the profile flag. A zero batch means trace directly.
        let first = self.count + 1;
        for i in 0..waves {
            let work = [
                pose,
                points.first + i * 3 * 32,
                points.count - i * 32,
                self.slot + first + i,
            ];
            let to = self.begin + self.count as usize * 16;
            dst[to..to + 16].copy_from_slice(bytemuck::bytes_of(&work));
            self.count += 1;
        }
        first
    }

    // Preserve the low 17 actor bits and the top profile bit. Extents
    // are nonnegative, so their sign bits carry the high two job bits.
    fn pack(record:&mut [u32;4], first:u32){
        debug_assert!(first<RAY_WORDS);
        record[0]|=(first&16383)<<17;
        record[2]|=(first&16384)<<17;
        record[3]|=(first&32768)<<16;
    }
}

#[test]
fn packed_sun_jobs_keep_the_actor_profile_and_fit_the_unused_stream() {
    let mut data = [0xff; 256];
    let mut jobs = RayJobs::new(64, 192, 1, 512);
    let one = SunPoints {
        shadow:0,
        first: 500,
        count: 53,
    };
    assert_eq!(jobs.next(), 4);
    for (n, actor) in [0, 0x8001ffff].into_iter().enumerate() {
        let mut record=[actor,0,0,0];
        RayJobs::pack(&mut record,jobs.schedule(&mut data, 3, one));
        let key=record[0];
        assert_eq!(key & 0x8001ffff, actor);
        assert_eq!((key >> 17) & 16383, 1 + 2 * n as u32);
    }
    for address in [0,1,16384,32769,65535] {
        let mut record=[0x8001ffff,17,1f32.to_bits(),0.5f32.to_bits()];
        RayJobs::pack(&mut record,address);
        assert_eq!(record[0]&0x8001ffff,0x8001ffff);
        assert_eq!(record[1],17);
        assert_eq!([record[2],record[3]].map(|b|f32::from_bits(b).abs()),[1.,0.5]);
        assert_eq!(((record[0]>>17)&16383) | ((record[2]>>31)<<14) | ((record[3]>>31)<<15),address);
    }
    assert_eq!(jobs.next(), 8);
    assert_eq!(jobs.schedule(&mut data, 3, one), 0);
    assert!(data[..128].iter().chain(&data[192..]).all(|&b| b == 255));
    for (i, words) in data[128..192].chunks_exact(16).enumerate() {
        let lane = i as u32 % 2;
        assert_eq!(
            bytemuck::pod_read_unaligned::<[u32; 4]>(words),
            [3, 500 + 96 * lane, 53 - 32 * lane, 129 + i as u32]
        );
    }
}

struct Resident {
    points: Vec<SunPoints>,
    jobs: [std::ops::Range<u32>; 2],
    regular: Option<SunPoints>,
    corners: [[u32;4];2],
    rig: [[u32;4];2],
    stream:[Vec<compact::Batch>;2],
    blockers: bool,
    spans:Vec<compact::Span>,
    words:[u32;2],
    buffer: Buffer,
    set: vk::DescriptorSet,
    vertex_offset: u64,
    index_offset: u64,
    count: u32,
    fine_start: u32,
    retained: u32,
    center_y: f32,
    radius: f32,
    cull_radius: f32,
    envelope: Vec<f32>,
    lens:u8,
    parts: u32,
    painted: bool,
    phases: u32,
    extent: [f32; 2],
    ranges: [Range; 2],
    sections: Vec<crate::crowd::Sections>,
    slices: [[Vec<Slice>; 2]; 2],
    casters: [Vec<Slice>; 2],
}

impl Resident {
    fn params(&self, first: u32) -> [u32; 7] {
        [
            self.center_y.to_bits(),
            self.radius.to_bits(),
            self.parts | (u32::from(self.lens)<<16) | (u32::from(self.painted) << 31),
            first,
            self.extent[0].to_bits(),
            self.extent[1].to_bits(),
            self.phases,
        ]
    }

    fn new(
        gpu: &mut Gpu,
        instances: &Buffer,
        unit_bytes: u64,
        sun: &Buffer,
        set: vk::DescriptorSet,
        source: &Model,
        cache: bool,
    ) -> Result<Self> {
        let [pose, images, vertices, indices] = source.buffers();
        let (cull_radius, envelope)=source.pose_bounds();

        let (point_table, points) = if cache {
            source.sun_points(gpu.props.limits.max_storage_buffer_range as usize)
        } else {
            (Vec::new(), Vec::new())
        };
        let (point_table,regular) = if cache && source.sections.is_empty() {
            source.mesh_corners(gpu.props.limits.max_storage_buffer_range as usize)
        } else { (point_table,None) };
        let mut point_table=point_table;
        let spans=if gpu.clusters.is_some(){
            compact::pack(source,&mut point_table,gpu.props.limits.max_storage_buffer_range.into())
        }else{vec![]};
        let extra: &[u8] = bytemuck::cast_slice(&point_table);
        // Views starts at the paint atlas. Extend it to the tail only
        // for a component library with packed samples and vertex ranks.
        // Keep the view and vertex offsets relative to Views unchanged.
        // Static geometry and an asset at the storage limit opt out.
        let samples = if cache && source.painted && source.sections.is_empty()
            && source.bytes() + extra.len() + source.part_count()*32 <= gpu.props.limits.max_storage_buffer_range as usize {
            source.joint_blockers()
        } else { Vec::new() };
        let tail: &[u8] = bytemuck::cast_slice(&samples);
        let joint_bytes = pose.len() + tail.len();
        let vertex_offset = (joint_bytes + images.len()) as u64;
        let index_offset = vertex_offset + vertices.len() as u64;
        let bytes = source.bytes() + extra.len() + tail.len();
        let view_bytes = if extra.is_empty() {
            images.len()
        } else {
            bytes - joint_bytes
        };
        ensure!(
            bytes <= gpu.props.limits.max_storage_buffer_range as usize,
            "crowd model exceeds device limits"
        );
        let buffer = gpu.create_buffer(
            "crowd-asset",
            bytes as u64,
            vk::BufferUsageFlags::STORAGE_BUFFER
                | vk::BufferUsageFlags::VERTEX_BUFFER
                | vk::BufferUsageFlags::INDEX_BUFFER
                | vk::BufferUsageFlags::TRANSFER_DST,
            MemoryLocation::GpuOnly,
        )?;
        if let Err(error) = gpu.upload_to_buffer(
            &buffer,
            0,
            &[pose, tail, images, vertices, indices, extra].concat(),
        ) {
            gpu.destroy_buffer(buffer);
            return Err(error);
        }
        let infos = [
            [vk::DescriptorBufferInfo::default()
                .buffer(instances.raw)
                .range(unit_bytes)],
            [vk::DescriptorBufferInfo::default()
                .buffer(buffer.raw)
                .range(joint_bytes as u64)],
            [vk::DescriptorBufferInfo::default()
                .buffer(buffer.raw)
                .offset(joint_bytes as u64)
                .range(view_bytes as u64)],
            [vk::DescriptorBufferInfo::default()
                .buffer(sun.raw)
                .range(sun.size)],
            // With no live poses this is a valid, unused alias of the
            // instance buffer. No extra allocation for a baked crowd.
            [vk::DescriptorBufferInfo::default()
                .buffer(instances.raw)
                .offset(if instances.size > unit_bytes {
                    unit_bytes
                } else {
                    0
                })
                .range(vk::WHOLE_SIZE)],
        ];
        let writes = std::array::from_fn::<_, 5, _>(|i| {
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(i as u32)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&infos[i])
        });
        unsafe {
            gpu.device.update_descriptor_sets(&writes, &[]);
        }
        Ok(Self {
            buffer,
            set,
            blockers: !samples.is_empty(),
            vertex_offset,
            index_offset,
            count: (indices.len() / size_of::<u32>()) as u32,
            fine_start: source.fine_start(),
            retained: source.retained,
            center_y: source.center_y(),
            radius: source.radius(),
            cull_radius,
            envelope,
            lens:source.lens,
            parts: source.part_count() as u32,
            painted: source.painted,
            phases: source.view_phases() as u32,
            extent: [source.half_size().x, source.half_size().y],
            ranges: Default::default(),
            sections: source.sections.clone(),
            points,
            jobs: Default::default(),
            regular,
            corners: Default::default(),
            rig: Default::default(),
            stream:Default::default(),
            spans,
            words:[((images.len()+vertices.len())/4) as u32,
                if !extra.is_empty() && images.len()%16==0{(images.len()/16) as u32}else{0}],
            slices: Default::default(),
            casters: Default::default(),
        })
    }
}

pub(super) struct CrowdDraw {
    clusters: Option<ash::ext::mesh_shader::Device>,
    profile:Option<profile::Profile>,
    capacity: usize,
    live_parts: usize,
    stride: usize,
    offset: [u32; 2],
    // Address of the first assembled figure, centre and probe extents.
    roots: Vec<[u32; 4]>,
    instances: Buffer,
    resident: Option<Buffer>,
    transfers:[Vec<vk::BufferCopy>;2],
    // Placement probes, profiles and transforms are interleaved, indexed
    // writes. Combine them in host memory before streaming to the GPU.
    placements: Vec<u8>,
    sun: Buffer,
    sample_start: Option<u64>,
    density: [u32;2],
    joint_range: [u32;2],
    storage:compact::Storage,
    contact: Option<SunMap>,
    grain: Option<grain::Grain>,
    pub(super) layer: Option<Layer>,
    pool: vk::DescriptorPool,
    models: Vec<Resident>,
    pipelines: Pipelines,
    visible: [bool; 2],
    reduce_depth: [bool; 2],
    pub(super) staged: [std::sync::atomic::AtomicU8; 2],
    mode:[std::sync::atomic::AtomicU8;2],
    cache_depth: [bool; 2],
    sight: [[f32; 5]; 2],
    span: [f32; 2],
    height: [u32; 2],
}

impl CrowdDraw {
    fn new(gpu: &mut Gpu, bodies: &BodyRenderer, sources: &[Model], units: usize) -> Result<Self> {
        let capacity = units
            .max(64)
            .checked_next_power_of_two()
            .context("crowd capacity overflow")?;
        let unit_bytes = capacity
            .checked_mul(2 * size_of::<DrawUnit>())
            .context("crowd size overflow")?;
        let live_parts = live_capacity(sources)?;
        let placement = sources.iter().any(|m| !m.sections.is_empty());
        let stride = live_parts * (size_of::<PartTransform>() + if placement { 16 } else { 0 });
        // At most one track transition per submitted figure. Keep a
        // separate tail of vec4s in each of the two live buffer ranges.
        let stride = stride + capacity * 16;
        let pose_bytes = 2 * stride;
        ensure!(
            unit_bytes.max(pose_bytes) <= gpu.props.limits.max_storage_buffer_range as usize,
            "crowd instances or poses exceed device limit"
        );
        // Two power-of-two arrays of at least 64 32-byte instances
        // align the pose stream to any supported storage buffer offset.
        let bytes = unit_bytes
            .checked_add(pose_bytes)
            .context("crowd stream size overflow")?;
        let instances = gpu.create_buffer(
            "crowd-units",
            bytes as u64,
            vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_SRC,
            MemoryLocation::CpuToGpu,
        )?;
        // One visibility word per instance and frame slot. Painted models
        // add sky and a small lamp visibility table (crowd_lamps.glsl).
        // If that table would exceed the storage limit, use per-fragment
        // lamp sampling. The original sun/sky ranges stay at the front.
        let all = (2 * capacity) as u64;
        let light_bytes = if sources.iter().any(|m| m.painted) {
            let probes = all * (2 + PROBE_WORDS) * 4;
            if probes <= gpu.props.limits.max_storage_buffer_range.into() {
                probes
            } else {
                all * 8
            }
        } else {
            all * 4
        };
        // Append two disjoint 32-bit visibility mask ranges after a
        // complete lamp table. When either index field or buffer would
        // overflow, keep direct vertex rays and the original layout.
        let cache = all <= 131072 && !Self::skip('j')
            && light_bytes > all * 8
            && sources
                .iter()
                .any(|m| m.painted && m.has_refinement())
            && light_bytes + 2 * (CORNER_BYTES + RAY_BYTES) <= u64::from(gpu.props.limits.max_storage_buffer_range);
        // Each parity has its own joint buffer. Cache a prefix of the
        // geometric actors, with identical inline sampling on overflow.
        let available=(gpu.props.limits.max_storage_buffer_range as u64)
            .saturating_sub(light_bytes+2*(CORNER_BYTES+RAY_BYTES)+64*131072);
        let (storage,light_bytes)=compact::Storage::reserve(gpu,light_bytes,if cache{available}else{0},capacity);
        let density = if cache && !Self::skip('D') && !Self::skip('l')
            && light_bytes + 2*(CORNER_BYTES+RAY_BYTES) + u64::from(DENSITY_WORDS)*8 + 64*4096
                <= u64::from(gpu.props.limits.max_storage_buffer_range) {
            [0,1].map(|p| (light_bytes/4) as u32 + p*DENSITY_WORDS)
        } else { [0; 2] };
        let light_bytes = if density[0] == 0 { light_bytes } else {
            light_bytes + u64::from(DENSITY_WORDS)*8
        };
        let budget = (gpu.props.limits.max_storage_buffer_range as u64)
            .saturating_sub(light_bytes+2*(CORNER_BYTES+RAY_BYTES))/64;
        let joints=if cache && !Self::skip('k') {
            (capacity as u64*6).clamp(4096,131072).min(budget)
        } else {0};
        let joint_range=[(light_bytes/32) as u32,joints as u32];
        let light_bytes = light_bytes + 64*joints + if cache {2 * CORNER_BYTES} else {0};
        let sample_start = cache.then_some(light_bytes);
        let light_bytes = light_bytes + if cache { 2 * RAY_BYTES } else { 0 };
        let sun = match gpu.create_buffer(
            "crowd-sun",
            light_bytes,
            vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::INDEX_BUFFER | vk::BufferUsageFlags::INDIRECT_BUFFER | vk::BufferUsageFlags::TRANSFER_DST,
            MemoryLocation::GpuOnly,
        ) {
            Ok(b) => b,
            Err(error) => {
                gpu.destroy_buffer(instances);
                return Err(error);
            }
        };
        // The same layout as other body passes. The close surface
        // also uses depth sampler 7 for moving contact shadows.
        let n = sources.len() as u32;
        let sizes = [
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::STORAGE_BUFFER,
                descriptor_count: 10 * n,
            },
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::COMBINED_IMAGE_SAMPLER,
                descriptor_count: 2 * n,
            },
        ];
        let pool = match unsafe {
            gpu.device.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .max_sets(n)
                    .pool_sizes(&sizes),
                None,
            )
        } {
            Ok(pool) => pool,
            Err(error) => {
                gpu.destroy_buffer(sun);
                gpu.destroy_buffer(instances);
                return Err(error.into());
            }
        };
        let resident=if !Self::skip('v') && capacity>=1024 && bytes<=128*1024*1024 &&
                gpu.props.device_type==vk::PhysicalDeviceType::DISCRETE_GPU {
            gpu.create_buffer("crowd-pose-resident",bytes as u64,
                vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_DST,
                MemoryLocation::GpuOnly).ok()
        }else{None};
        let mut models = Vec::with_capacity(sources.len());
        let mut contact = None;
        let mut grain = None;
        let mut layer = None;
        let init = (|| -> Result<Pipelines> {
            storage.upload(gpu,&sun)?;
            let layouts = vec![bodies.set_layout; sources.len()];
            let sets = unsafe {
                gpu.device.allocate_descriptor_sets(
                    &vk::DescriptorSetAllocateInfo::default()
                        .descriptor_pool(pool)
                        .set_layouts(&layouts),
                )?
            };
            if sources.iter().any(|m| m.fine_start() != 0) {
                // Keep this resolution in sync with crowd_near.glsl.
                contact = Some(SunMap::new(gpu, "crowd-contact", 1536)?);
                grain = Some(grain::Grain::new(gpu)?);
            }
            for (source, set) in sources.iter().zip(sets) {
                if let Some(g)=&grain {g.bind(&gpu.device,set);}
                if let Some(map) = contact.as_ref() {
                    let info = [vk::DescriptorImageInfo::default()
                        .sampler(map.sampler)
                        .image_view(map.image.view)
                        .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
                    let write = [vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(7)
                        .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                        .image_info(&info)];
                    unsafe {
                        gpu.device.update_descriptor_sets(&write, &[]);
                    }
                }
                models.push(Resident::new(
                    gpu,
                    resident.as_ref().unwrap_or(&instances),
                    unit_bytes as u64,
                    &sun,
                    set,
                    source,
                    cache,
                )?);
            }
            if sources.iter().any(|m| m.painted) {
                layer = Layer::new(gpu, &bodies.depth, [bodies.frame_layout, bodies.set_layout],storage.enabled())?;
            }
            Pipelines::new(
                gpu,
                bodies.layout,
                bodies.format,
                bodies.depth.format,
                contact.is_some(),
                layer.as_ref(),
            )
        })();
        match init {
            Ok(pipelines) => Ok(Self {
                clusters: gpu.clusters.clone(),
                profile:if layer.is_some()&&!Self::skip('m'){profile::Profile::new(gpu)}else{None},
                capacity,
                live_parts,
                stride,
                offset: [0; 2],
                roots: vec![[0; 4]; sources.len()],
                instances,
                resident,
                transfers:Default::default(),
                placements:Vec::new(),
                sun,
                sample_start,
                density,
                joint_range,
                storage,
                contact,
                grain,
                layer,
                pool,
                models,
                pipelines,
                visible: [false; 2],
                reduce_depth: [false; 2],
                staged: Default::default(),
                mode:Default::default(),
                cache_depth: [false; 2],
                sight: [[0.; 5]; 2],
                span: [0.; 2],
                height: [0; 2],
            }),
            Err(error) => {
                unsafe {
                    gpu.device.destroy_descriptor_pool(pool, None);
                }
                if let Some(layer) = layer {
                    layer.destroy(gpu);
                }
                if let Some(g)=grain{g.destroy(gpu);}
                if let Some(map) = contact {
                    map.destroy(gpu);
                }
                if let Some(b)=resident{gpu.destroy_buffer(b);}
                for resident in models {
                    gpu.destroy_buffer(resident.buffer);
                }
                gpu.destroy_buffer(sun);
                gpu.destroy_buffer(instances);
                Err(error)
            }
        }
    }

    pub(super) fn set_format(
        &mut self,
        gpu: &Gpu,
        layout: vk::PipelineLayout,
        format: vk::Format,
        depth: vk::Format,
    ) -> Result<()> {
        let next = Pipelines::new(
            gpu,
            layout,
            format,
            depth,
            self.contact.is_some(),
            self.layer.as_ref(),
        )?;
        std::mem::replace(&mut self.pipelines, next).destroy(&gpu.device);
        Ok(())
    }

    fn upload(&mut self, parity: usize, frame: &Frame) -> Result<()> {
        if let Some(profiler)=&mut self.profile{profiler.collect(parity);}
        self.visible[parity] = false;
        let count = frame.counts().submitted();
        if count == 0 {
            return Ok(());
        }
        ensure!(
            count <= self.capacity,
            "{count} visible crowd units exceed capacity {}",
            self.capacity
        );
        ensure!(
            frame.buffers().len() == self.models.len(),
            "different crowd model table"
        );
        ensure!(
            frame.posed_parts() <= self.live_parts,
            "different crowd pose budget"
        );
        let bytes = size_of::<DrawUnit>();
        let mut first = self.capacity * parity;
        let mut painted = 0;
        let dst = self
            .instances
            .mapped_slice_mut()
            .context("crowd buffer is not mapped")?;
        for (i, (model, (stride, [refined, near, assembled, far]))) in
            self.models.iter_mut().zip(frame.buffers()).enumerate()
        {
            ensure!(
                stride == 0 || stride == model.parts as usize,
                "crowd pose does not match the installed skeleton"
            );
            ensure!(
                refined.is_empty() || model.fine_start > 0,
                "missing fine crowd surface"
            );
            let mut casts=[0;3];
            let bound = MeshBound {
                envelope: &model.envelope,
                center_y: model.center_y,
                radius: model.cull_radius,
                lens: model.lens,
            };
            model.ranges[parity] = Range {
                first: first as u32,
                refined: (refined.len() / bytes) as u32,
                detail: ((refined.len() + near.len() + assembled.len()) / bytes) as u32,
                assembled: (assembled.len() / bytes) as u32,
                distant: (far.len() / bytes) as u32,
                fine: {
                    let start = first * bytes;
                    frame.write_refined(i, &mut dst[start..start+refined.len()],
                        bound, &mut casts)
                },
                casts,
                regular: {
                    let start = first * bytes + refined.len();
                    frame.write_regular(i, &mut dst[start..start+near.len()],
                        bound, model.extent[1], model.painted)
                },
            };
            if model.painted {
                painted += model.ranges[parity].detail + model.ranges[parity].distant;
            }
            self.roots[i] = [
                (first + (refined.len() + near.len()) / bytes) as u32,
                model.center_y.to_bits(),
                model.extent[0].to_bits(),
                model.extent[1].to_bits(),
            ];
            first += (refined.len() + near.len()) / bytes;
            for data in [assembled, far] {
                let start = first * bytes;
                dst[start..start + data.len()].copy_from_slice(data);
                first += data.len() / bytes;
            }
        }
        let mut written = 0;
        let [first_joint,joints]=self.joint_range;
        let mut reserved=0;
        for m in &mut self.models {
            m.rig[parity]=[0,0,0,self.density[parity]];
            if m.sections.is_empty() && m.parts>0 {
                let range=m.ranges[parity];
                let count=range.detail.min((joints-reserved)/m.parts);
                m.rig[parity]=[range.first,count,first_joint+parity as u32*joints+reserved,self.density[parity]];
                reserved+=count*m.parts;
            }
            m.corners[parity] = [0;4];
            if let (Some(mesh),Some(base)) = (m.regular,self.sample_start) {
                let slot = ((base - (2-parity as u64)*CORNER_BYTES)/4) as u32;
                let waves = mesh.count.div_ceil(32);
                let range = m.ranges[parity];
                let skip=if self.storage.enabled(){range.fine[0]}else{0};
                let count = (range.refined-skip+range.regular[0]).min((CORNER_WORDS-written)/waves).min(65535);
                m.corners[parity] = [range.first+skip,count,slot+written,waves];
                written += count*waves;
            }
        }
        let poses = frame.pose_bytes();
        let at = 2 * self.capacity * bytes + parity * self.stride;
        dst[at..at + poses.len()].copy_from_slice(poses);
        // First the ordinary live pose stream (3 vec4 per joint). Then
        // the chosen pieces grouped by surface, one additional vec4 each
        // to refer to the full figure's instance and lighting. Hidden
        // and unused components never enter either stream.
        self.offset[parity] = ((parity * self.stride + poses.len()) / 16) as u32;
        let start = poses.len();
        let stream=dst;
        if self.placements.len()<self.stride{self.placements.resize(self.stride,0);}
        let dst=&mut self.placements[..];
        // Put profiles at the other end of this frame's pool. Each
        // occupies one slot. Plain placements keep the same layout.
        let tracks = self.stride - self.capacity * 16;
        let transitions = bytemuck::cast_slice(&frame.transitions);
        stream[at + tracks..at + tracks + transitions.len()].copy_from_slice(transitions);
        let end = tracks - frame.profiles.len() * 64;
        let profile_base = ((parity * self.stride + end) / 16) as u32;
        let (spare, slot) = match self.sample_start {
            Some(base) => (
                self.live_parts - frame.posed_parts(),
                base + parity as u64 * RAY_BYTES,
            ),
            None => (0, 0),
        };
        let mut jobs = RayJobs::new(0, end, spare, slot);
        jobs.first+=(parity*self.stride/16) as u32;
        let mut n = 0;
        for (model, groups) in self.models.iter_mut().zip(frame.components()) {
            model.jobs[parity] = jobs.next()..jobs.next();
            model.casters[parity].clear();
            let lists = &mut model.slices[parity];
            for list in lists.iter_mut() {
                list.clear();
            }
            if groups.is_empty() {
                continue;
            }
            ensure!(
                groups.len() == model.sections.len(),
                "incompatible component library"
            );
            for (section, (parts, draws)) in model.sections.iter().zip(groups).enumerate() {
                for level in 0..2 {
                    let placements = &draws[level];
                    if placements.is_empty() {
                        continue;
                    }
                    ensure!(!parts[level].is_empty(), "missing component geometry");
                    let mut push = |first: u32, end: u32, fade:bool, shadow:bool,layer:u8| {
                        if first == end {return;}
                        let slice = Slice {
                            indices: if shadow && !model.points.is_empty() {
                                let begin=model.points[section].shadow;
                                begin..begin+parts[level].len() as u32
                            }else{parts[level].clone()},
                            first,
                            count: end - first,
                            fade,layer,
                        };
                        if shadow {model.casters[parity].push(slice);}
                        else {lists[level].push(slice);}
                    };
                    let original = kept_order() && !placements.iter().any(|p| p.bin == 2);
                    // Subdivide the first two bins into short ranges. The
                    // cast pass can still consume one contiguous slice.
                    const LAYERS: usize = 7;
                    let key = |bin:u8,depth:u8| match bin {
                        0 | 1 => LAYERS*bin as usize+(depth as usize).min(LAYERS-1),
                        _ => 2*LAYERS+bin as usize-2,
                    };
                    let mut cursor = [0; 2*LAYERS + 3];
                    if original {
                        let mut first = n;
                        let mut fade = placements[0].bin >= 3;
                        for (j, selected) in placements.iter().enumerate() {
                            if (selected.bin >= 3) != fade {
                                push(first,n + j as u32,fade,false,0);
                                first = n + j as u32;
                                fade = !fade;
                            }
                        }
                        let end = n + placements.len() as u32;
                        push(first,end,fade,false,0);
                        if level==1 {push(n,end,false,true,0);}
                        cursor[0] = n;
                        n=end;
                    } else {
                        // Stable counting sort directly into the host
                        // placement stream. The shadow interval overlaps
                        // both colour intervals (crowd/visibility.rs).
                        for selected in placements {
                            cursor[key(selected.bin,selected.layer)] += 1;
                        }
                        for c in &mut cursor {
                            let size = *c;
                            *c=n;
                            n+=size;
                        }
                        if level==1 {
                            for start in [0,LAYERS] {
                                for j in 0..LAYERS {
                                    push(cursor[start+j],cursor[start+j+1],false,false,j as u8);
                                }
                            }
                            push(cursor[LAYERS],cursor[2*LAYERS+2],false,true,0);
                        } else {
                            push(cursor[0],cursor[2*LAYERS],false,false,0);
                        }
                        push(cursor[2*LAYERS+1],n,true,false,0);
                    }
                    for selected in placements {
                        let bin = if original {0}else{key(selected.bin,selected.layer)};
                        let n = cursor[bin];
                        cursor[bin] += 1;
                        let offset = start + n as usize * 64;
                        let mut data = self.roots[selected.source];
                        data[0] += selected.instance;
                        if let Some(i) = selected.profile {
                            let mut profile = frame.profiles[i as usize];
                            profile[0][0] = f32::from_bits(data[1]);
                            let to = end + i as usize * 64;
                            dst[to..to + 64].copy_from_slice(bytemuck::bytes_of(&profile));
                            data[0] |= 1 << 31;
                            data[1] = profile_base + i * 4;
                        }
                        if level == 1 && selected.bin != 2 && selected.probe && !model.points.is_empty()
                            && (!self.storage.enabled()||selected.bin>=3) {
                            RayJobs::pack(&mut data,jobs.schedule(
                                dst,
                                self.offset[parity] + 4 * n,
                                model.points[section],
                            ));
                        }
                        dst[offset..offset + 16].copy_from_slice(bytemuck::bytes_of(&data));
                        dst[offset + 16..offset + 64]
                            .copy_from_slice(bytemuck::bytes_of(&selected.transform));
                    }
                }
            }
            lists[1].sort_by_key(|s|s.layer);
            model.jobs[parity].end = jobs.next();
        }
        self.storage.plan(parity,&mut self.models);
        if let Some(p)=&self.profile{p.geometry(&self.models,parity);}
        let live=start+n as usize*64;
        debug_assert!(live <= jobs.begin);
        let jobs_end=jobs.begin+jobs.count as usize*16;
        debug_assert!(jobs_end<=end);
        for span in [start..live,jobs.begin..jobs_end,end..tracks]{
            if !span.is_empty(){stream[at+span.start..at+span.end].copy_from_slice(&dst[span]);}
        }
        if self.resident.is_some(){
            let copies=&mut self.transfers[parity];
            copies.clear();
            for range in [parity*self.capacity*bytes..first*bytes,at..at+live,
                at+jobs.begin..at+jobs_end,at+end..at+tracks+transitions.len()] {
                if range.is_empty(){continue;}
                copies.push(vk::BufferCopy::default()
                    .src_offset(range.start as u64).dst_offset(range.start as u64).size(range.len() as u64));
            }
        }
        // At small counts the full-screen reduction costs more than
        // it saves. Only painted units have a sky visibility record.
        self.staged[parity].store(0,std::sync::atomic::Ordering::Relaxed);
        self.reduce_depth[parity] = painted>=64;
        // Count visible fine placements. Unlike total population this
        // excludes distant formations and the shadow-only interval.
        let close = self.models.iter().flat_map(|m|&m.slices[parity][1])
            .map(|s|s.count).sum::<u32>();
        self.cache_depth[parity]=close>=2800;
        self.visible[parity] = true;
        self.sight[parity] = frame.sight;
        self.span[parity] = frame.span;
        self.height[parity] = frame.height;
        Ok(())
    }

    pub(super) fn can_stage(&self,parity:usize)->bool{
        self.pipelines.cull.is_some() && self.models.iter().any(|m|!m.stream[parity].is_empty()) && !Self::skip('m')
    }
    pub(super) fn begin_selection(&self,d:&ash::Device,cb:vk::CommandBuffer,layout:vk::PipelineLayout,
        set:vk::DescriptorSet,parity:usize,pass:[f32;4]){
        unsafe{
            d.cmd_push_constants(cb,layout,STAGES,0,bytemuck::bytes_of(&pass));
            d.cmd_push_constants(cb,layout,STAGES,44,bytemuck::bytes_of(&self.sight[parity]));
        }
        self.staged[parity].store(2,std::sync::atomic::Ordering::Relaxed);
        assert!(self.cull(d,cb,layout,set,parity,pass));
    }
    pub(super) fn cache_depth(&self,parity:usize)->bool{
        self.cache_depth[parity] && self.pipelines.cached.is_some()
    }

    pub(super) fn visible(&self, parity: usize) -> bool {
        self.visible[parity]
    }

    /// (diagnostic, LV_CROWD_SKIP: the letters of what a frame leaves
    /// out, to tell what each part of drawing a crowd costs - c the
    /// casters of the close shadow map, g the shadows laid on the
    /// ground, m the meshes, d the distant views, r the resolve of the
    /// multisampled layer, l the lighting computed beforehand, p the
    /// lamps on every figure, P those on meshes, q those on distant
    /// views; and in `crowd`, f the fine geometry of the closest and b
    /// the band of sizes across which a mesh and its distant view are
    /// both drawn. o is not a part left out: it keeps the order pieces
    /// were drawn in before masked ones were put after the rest.)
    ///
    /// Among a town’s market stalls at 2560x1440, 151 meshes
    /// and 650 distant views (2026-12-16): 1.35 ms in all, of which the
    /// meshes 0.96 (0.8 of that the seven figures nearest the eye, by
    /// the pixels they cover: their fine geometry, their lamps and the
    /// order of their pieces change it by under a tenth), the distant
    /// views 0.29 (0.26 of it their lamps, each with its ray, before
    /// they were walked once a pixel), the resolve 0.13, the lighting
    /// 0.13, the close shadow map 0.05 and the ground shadows 0.03.
    ///
    /// On foot in the same town a day later (137 meshes, about 600
    /// distant views, 1.34 million triangles, averages over twenty
    /// seconds): 1.55 ms in all before the two changes of order below,
    /// 1.50 after. Meshes 1.0: their pixels' shading 0.42 (the grain of
    /// cloth 0.12, the contact shadow 0.07, haze 0.07 and highlight
    /// 0.07), filling them 0.27, the vertex shader's own work 0.17 and
    /// bringing 2.7 million vertices through at all 0.15. The fine
    /// geometry of the nearest is a hundredth of it; a sun ray from a
    /// vertex is none of it; so is the number of draws (every piece
    /// drawn by itself, five times as many, costs the same). What
    /// there is to have is in the count of vertices: most are in
    /// figures a few dozen pixels tall, whose voxels are smaller than
    /// a pixel.
    fn skip(part: char) -> bool {
        static PARTS: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        PARTS
            .get_or_init(|| std::env::var("LV_CROWD_SKIP").unwrap_or_default())
            .contains(part)
    }

    pub(super) fn cast(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        layout: vk::PipelineLayout,
        parity: usize,
        sun_up: bool,
    ) {
        let (Some(map), Some((pipeline, _, _))) = (&self.contact, &self.pipelines.contact) else {
            return;
        };
        let mut active = false;
        for m in &self.models {
            let range = m.ranges[parity];
            if range.refined == 0 && m.slices[parity][1].is_empty() && m.casters[parity].is_empty() {
                continue;
            }
            unsafe {
                if !active {
                    map.begin(d, cb);
                    // The fine receiver also shades close materials
                    // by lamplight. Leave it a valid, empty shadow map
                    // without submitting any geometry after sunset.
                    if !sun_up || Self::skip('c') {
                        map.finish(d, cb);
                        return;
                    }
                    d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::GRAPHICS, *pipeline);
                    active = true;
                }
                let shape = m.params(if m.sections.is_empty() {
                    (parity * self.stride / 16) as u32
                } else {
                    self.offset[parity]
                });
                d.cmd_push_constants(cb, layout, STAGES, 16, bytemuck::bytes_of(&shape));
                d.cmd_push_constants(cb, layout, STAGES, 80, bytemuck::bytes_of(&m.rig[parity]));
                d.cmd_bind_descriptor_sets(
                    cb,
                    vk::PipelineBindPoint::GRAPHICS,
                    layout,
                    1,
                    &[m.set],
                    &[],
                );
                d.cmd_bind_vertex_buffers(cb, 0, &[m.buffer.raw], &[m.vertex_offset]);
                d.cmd_bind_index_buffer(cb, m.buffer.raw, m.index_offset, vk::IndexType::UINT32);
                let [masked,pairs]=range.fine;
                for (offset,count) in [0,masked,pairs].into_iter().zip(range.casts) {
                    if count!=0 {
                        d.cmd_draw_indexed(cb,m.count-m.fine_start,count,
                            m.regular.map_or(m.fine_start,|mesh|mesh.shadow),0,range.first+offset);
                    }
                }
                for draw in &m.casters[parity] {
                    draw.draw(d, cb);
                }
            }
        }
        if active {
            map.finish(d, cb);
        }
    }

    pub(super) fn record(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        bodies: &BodyRenderer,
        parity: usize,
        pass: [f32; 4],
        multisampled: bool,
        frame_set:vk::DescriptorSet,
    ) {
        let layout = bodies.layout;
        let lit = bodies.point_lights[parity] && !Self::skip('p');
        let resolve=if self.cache_depth(parity){self.pipelines.cached}else{self.pipelines.resolve};
        let ground = if !multisampled
            && bodies.sun_up[parity]
            && self
                .models
                .iter()
                .any(|m| m.ranges[parity].refined > 0 || !m.slices[parity][1].is_empty() || !m.casters[parity].is_empty())
        {
            self.pipelines.contact.as_ref().map(|p| p.2)
        } else {
            None
        }
        .unwrap_or(self.pipelines.ground);
        unsafe {
            if !multisampled && bodies.sun_up[parity] && !Self::skip('g')
               && !Self::skip('r') && self.storage.enabled(){
                if let (Some(layer),Some(resolve))=(&self.layer,resolve){
                    layer.overlay(d,cb,resolve,pass,-self.span[parity]);
                    d.cmd_bind_descriptor_sets(cb,vk::PipelineBindPoint::GRAPHICS,layout,0,&[frame_set],&[]);
                }
            }
            d.cmd_push_constants(cb, layout, STAGES, 0, bytemuck::bytes_of(&pass));
            d.cmd_push_constants(
                cb,
                layout,
                STAGES,
                44,
                bytemuck::bytes_of(&self.sight[parity]),
            );
            // A change of pipeline is the dearest thing between two
            // draws, and a town's crowd is many models of a few figures
            // each (94 with meshes in a market street, 137 figures):
            // drawn model by model, each with its near pieces, its
            // ordinary ones, its masked ones and its distant views,
            // that was four or five changes a model. So each pipeline
            // goes round the models in turn, and a model's own state
            // (its set, its buffers) is bound again for each.
            let place = |m: &Resident| {
                // Graphics uses gl_InstanceIndex for units. The compute
                // pass instead needs the first instance of each dispatch.
                let shape = m.params(if m.sections.is_empty() {
                    (parity * self.stride / 16) as u32
                } else {
                    self.offset[parity]
                });
                d.cmd_push_constants(cb, layout, STAGES, 16, bytemuck::bytes_of(&shape));
                d.cmd_bind_descriptor_sets(
                    cb,
                    vk::PipelineBindPoint::GRAPHICS,
                    layout,
                    1,
                    &[m.set],
                    &[],
                );
            };
            // The shadows laid on the ground.
            if !multisampled && bodies.sun_up[parity] && !Self::skip('g') {
                let mut bound = false;
                for m in &self.models {
                    let Range { first, detail, distant, .. } = m.ranges[parity];
                    if detail + distant == 0 {
                        continue;
                    }
                    if !bound {
                        if let Some(layer) = &self.layer {
                            d.cmd_bind_descriptor_sets(cb, vk::PipelineBindPoint::GRAPHICS,
                                layer.underlay, 2, &[layer.set], &[]);
                        }
                        d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::GRAPHICS, ground);
                        bound = true;
                    }
                    place(m);
                    d.cmd_draw(cb, 4, detail + distant, 0, first);
                }
            }
            if !multisampled{self.mark(cb,parity,8);}
            if multisampled || self.layer.is_none() {
                // The meshes: what keeps its coverage before what has a
                // programmable mask, and the near pieces before the
                // rest.
                if !Self::skip('m') {
                    let ordinary = &self.pipelines.detail;
                    let receive = self
                        .pipelines
                        .contact
                        .as_ref()
                        .map_or(ordinary, |(_, pass, _)| pass);
                    let lit = lit && !Self::skip('P');
                    let staged=self.staged[parity].load(std::sync::atomic::Ordering::Relaxed)>=2;
                    if !staged {self.mark(cb,parity,2);}
                    let use_window = self.pipelines.window.is_some()
                        && bodies.trace_height[parity] <= self.height[parity];
                    let culling=multisampled&&self.cull(d,cb,layout,frame_set,parity,pass);
                    for (masked, pass, level, window) in [
                        (false, receive, 1, false),
                        (false, ordinary, 0, false),
                        (false, ordinary, 0, true),
                        (true, receive, 1, false),
                        (true, ordinary, 0, false),
                    ] {
                        if window && !use_window { continue; }
                        let mut bound = false;
                        for m in &self.models {
                            let Range {
                                first, refined, detail, assembled, fine: [fine_mask, pair_start],
                                regular: [grid_start, mask_start], ..
                            } = m.ranges[parity];
                            let regular = detail - assembled;
                            let held = masked && level == 0 && m.retained!=0 && m.ranges[parity].distant!=0;
                            if !held && regular == 0 && m.sections.is_empty() {
                                continue;
                            }
                            let whole = if level == 1 {
                                let (begin, end) = if masked { (fine_mask, refined) } else { (0, fine_mask) };
                                (end > begin).then(|| Slice {
                                    indices: m.fine_start..m.count,
                                    first: first + begin,
                                    count: end - begin,
                                    fade: masked, layer: 0,
                                })
                            } else {
                                let (begin, end) = if masked {
                                    (mask_start, regular - refined)
                                } else if window {
                                    (grid_start, mask_start)
                                } else {
                                    (0, if use_window { grid_start } else { mask_start })
                                };
                                (end > begin).then(|| Slice {
                                    indices: 0..if m.fine_start == 0 { m.count } else { m.fine_start },
                                    first: first + refined + begin,
                                    count: end - begin,
                                    fade: masked, layer: 0,
                                })
                            };
                            let paired = (level == 0 && masked && pair_start < refined).then(|| Slice {
                                indices: 0..m.fine_start,
                                first: first + pair_start,
                                count: refined - pair_start,
                                fade: true, layer: 0,
                            });
                            let mut slices = whole
                                .iter()
                                .chain(paired.iter())
                                .chain(m.slices[parity][level].iter().filter(|s| !window && s.fade == masked))
                                .peekable();
                            let stage=2*masked as u8+u8::from(level==0);
                            let use_gather=culling&&m.stream[parity].iter().any(|v|v.stage==stage);
                            if use_gather && window{continue;}
                            if !use_gather && !held && slices.peek().is_none() {
                                continue;
                            }
                            if use_gather{
                                place(m);
                                d.cmd_push_constants(cb,layout,STAGES,64,bytemuck::bytes_of(&m.corners[parity]));
                                d.cmd_push_constants(cb,layout,STAGES,80,bytemuck::bytes_of(&m.rig[parity]));
                                self.emit(d,cb,layout,parity,m,lit,stage);
                                bound=false;
                                if !held{continue;}
                            }
                            if !bound {
                                d.cmd_bind_pipeline(
                                    cb,
                                    vk::PipelineBindPoint::GRAPHICS,
                                    if window { self.pipelines.window.as_ref().unwrap().get(lit) }
                                    else { pass.get(lit, masked) },
                                );
                                bound = true;
                            }
                            place(m);
                            d.cmd_push_constants(cb, layout, STAGES, 64, bytemuck::bytes_of(&m.corners[parity]));
                            d.cmd_push_constants(cb, layout, STAGES, 80, bytemuck::bytes_of(&m.rig[parity]));
                            d.cmd_bind_vertex_buffers(cb, 0, &[m.buffer.raw], &[m.vertex_offset]);
                            d.cmd_bind_index_buffer(
                                cb,
                                m.buffer.raw,
                                m.index_offset,
                                vk::IndexType::UINT32,
                            );
                            if !use_gather {for slice in slices {
                                slice.draw(d, cb);
                            }}
                            if held {
                                // Same palette, frame slot, joint bank and MSAA fade.
                                // Fetch the two sun samples of this instance's image.
                                let atlas=[0u32,0,u32::MAX,0];
                                d.cmd_push_constants(cb,layout,STAGES,64,bytemuck::bytes_of(&atlas));
                                d.cmd_draw_indexed(cb,m.retained,m.ranges[parity].distant,0,0,first+detail);
                            }
                        }
                        if masked || level == 1 || !use_window || window {
                            self.mark(cb,parity,3 + 2*usize::from(masked) + (1-level));
                        }
                    }
                }
                // The distant views.
                if !Self::skip('d') {
                    let mut bound = false;
                    for m in &self.models {
                        let Range { first, detail, distant, .. } = m.ranges[parity];
                        if distant == 0 {
                            continue;
                        }
                        if !bound {
                            d.cmd_bind_pipeline(
                                cb,
                                vk::PipelineBindPoint::GRAPHICS,
                                self.pipelines.distant.get(lit && !Self::skip('q')),
                            );
                            bound = true;
                        }
                        place(m);
                        d.cmd_draw(cb, 4, distant, 0, first + detail);
                    }
                }
            }
        }
        if multisampled{self.mark(cb,parity,7);}
        if !multisampled && !Self::skip('r') {
            if let (Some(layer), Some(resolve)) = (&self.layer, resolve) {
                layer.overlay(d, cb, resolve, pass, self.span[parity]);
            }
        }
        if !multisampled{self.mark(cb,parity,9);}
    }

    pub(super) fn destroy(self, gpu: &mut Gpu) {
        if let Some(p)=self.profile{p.destroy();}
        self.pipelines.destroy(&gpu.device);
        if let Some(layer) = self.layer {
            layer.destroy(gpu);
        }
        unsafe {
            gpu.device.destroy_descriptor_pool(self.pool, None);
        }
        if let Some(g)=self.grain{g.destroy(gpu);}
        if let Some(map) = self.contact {
            map.destroy(gpu);
        }
        gpu.destroy_buffer(self.instances);
        if let Some(b)=self.resident{gpu.destroy_buffer(b);}
        gpu.destroy_buffer(self.sun);
        for resident in self.models {
            gpu.destroy_buffer(resident.buffer);
        }
    }
}

impl BodyRenderer {
    /// Current instance capacity per frame. When the caller retains the same
    /// immutable model table, route edits need only the existing frame upload.
    pub fn crowd_capacity(&self) -> usize {
        self.crowd.as_ref().map_or(0, |draw| draw.capacity)
    }

    /// Install a shared animation table, reserving two frames of instance
    /// data. Replacement waits for earlier commands before retiring buffers.
    pub fn set_crowd(&mut self, gpu: &mut Gpu, models: &[Model], units: usize) -> Result<()> {
        if models.is_empty() && self.crowd.is_none() {
            return Ok(());
        }
        self.install_crowd(gpu, models, units, |_, _| Ok(()))
    }

    /// Publish a procedural rebuild as a single change. If any allocation
    /// fails, keep the old world, rig and formation buffers together.
    pub fn set_world_with_crowd(
        &mut self,
        gpu: &mut Gpu,
        table: Option<&crate::world::PrefabTable>,
        bodies: &[([u32; 3], &[u8])],
        models: &[Model],
        units: usize,
    ) -> Result<()> {
        self.install_crowd(gpu, models, units, |renderer, gpu| {
            renderer.set_world_models(gpu, table, bodies)
        })
    }

    fn install_crowd(
        &mut self,
        gpu: &mut Gpu,
        models: &[Model],
        units: usize,
        publish: impl FnOnce(&mut Self, &mut Gpu) -> Result<()>,
    ) -> Result<()> {
        let next = (!models.is_empty())
            .then(|| CrowdDraw::new(gpu, self, models, units))
            .transpose()?;
        let result = unsafe { gpu.device.device_wait_idle() }
            .map_err(anyhow::Error::from)
            .and_then(|()| publish(self, gpu));
        if let Err(error) = result {
            if let Some(draw) = next {
                draw.destroy(gpu);
            }
            return Err(error);
        }
        if let Some(old) = std::mem::replace(&mut self.crowd, next) {
            old.destroy(gpu);
        }
        Ok(())
    }

    /// Call after waiting for this parity's fence.
    pub fn upload_crowd(&mut self, parity: usize, frame: &Frame) -> Result<()> {
        ensure!(parity < 2, "invalid frame parity");
        if let Some(crowd) = &mut self.crowd {
            crowd.upload(parity, frame)
        } else {
            ensure!(frame.counts().submitted() == 0, "no crowd assets installed");
            Ok(())
        }
    }

    // Small groups are lit alongside the trace. For a crowd, defer until
    // final depths are available to reject hidden primary draws. The sun
    // map and ground projections keep every caster in either case.
    pub(crate) fn record_formation_light(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        frame_set: vk::DescriptorSet,
        parity: usize,
        area: Option<vk::Extent2D>,
    ) {
        let Some(draw) = self.crowd.as_ref().filter(|draw| draw.visible(parity)) else {
            return;
        };
        if area.is_none() && !draw.transfers[parity].is_empty() {
            if let Some(target)=&draw.resident {
                use vk::{PipelineStageFlags2 as S,AccessFlags2 as A};
                unsafe{
                    d.cmd_copy_buffer(cb,draw.instances.raw,target.raw,&draw.transfers[parity]);
                    let fence=vk::MemoryBarrier2::default().src_stage_mask(S::COPY)
                        .src_access_mask(A::TRANSFER_WRITE)
                        .dst_stage_mask(S::COMPUTE_SHADER|S::ALL_GRAPHICS)
                        .dst_access_mask(A::SHADER_STORAGE_READ);
                    d.cmd_pipeline_barrier2(cb,&vk::DependencyInfo::default().memory_barriers(&[fence]));
                }
            }
        }
        if CrowdDraw::skip('l'){return;}
        let depth = draw.pipelines.depth.filter(|_| draw.reduce_depth[parity]&&draw.mode[parity].load(std::sync::atomic::Ordering::Relaxed)==0);
        if depth.is_some() != area.is_some() {
            return;
        }
        let area = area.unwrap_or_default();
        let target = [area.width as f32, area.height as f32];
        let mut any = false;
        unsafe {
            d.cmd_push_constants(cb, self.layout, STAGES, 0, bytemuck::bytes_of(&target));
            if let Some(depth) = depth {
                let barrier = [vk::MemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                    .src_access_mask(vk::AccessFlags2::SHADER_STORAGE_WRITE)
                    .dst_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                    .dst_access_mask(
                        vk::AccessFlags2::SHADER_STORAGE_READ
                            | vk::AccessFlags2::SHADER_STORAGE_WRITE,
                    )];
                let sync = vk::DependencyInfo::default().memory_barriers(&barrier);
                d.cmd_pipeline_barrier2(cb, &sync);
                d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, depth);
                d.cmd_bind_descriptor_sets(
                    cb,
                    vk::PipelineBindPoint::COMPUTE,
                    self.layout,
                    0,
                    &[frame_set],
                    &[],
                );
                d.cmd_dispatch(cb, area.width.div_ceil(16), area.height.div_ceil(16), 1);
                d.cmd_pipeline_barrier2(cb, &sync);
            }
            // Dispatch each class together. One group covers one mesh
            // or four distant units with eight sky and sun samples each.
            for distant in [false, true] {
                let per_group = if distant { 4 } else { 1 };
                let mut bound = false;
                for m in &draw.models {
                    let range = m.ranges[parity];
                    let (mut first, mut left) = if distant {
                        if !m.painted {
                            continue;
                        }
                        (range.first + range.detail, range.distant)
                    } else {
                        (range.first, range.detail)
                    };
                    if left == 0 {
                        continue;
                    }
                    if !bound {
                        let pipeline = draw.pipelines.light.get(distant);
                        d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, pipeline);
                        bound = true;
                        any = true;
                    }
                    d.cmd_bind_descriptor_sets(
                        cb,
                        vk::PipelineBindPoint::COMPUTE,
                        self.layout,
                        0,
                        &[frame_set, m.set],
                        &[],
                    );
                    while left > 0 {
                        let count = left.min(65535 * per_group);
                        let mut params = m.params(first);
                        if !distant {
                            // Include refinement and live pose margins.
                            params[1] = m.cull_radius.to_bits();
                        }
                        params[6] = if distant { count } else { 0 };
                        d.cmd_push_constants(cb, self.layout, STAGES, 16, bytemuck::bytes_of(&params));
                        d.cmd_dispatch(cb, count.div_ceil(per_group), 1, 1);
                        first += count;
                        left -= count;
                    }
                }
            }
            if let Some(pass) = draw.pipelines.joints {
                let grid = draw.density[parity];
                if grid != 0 {
                    use vk::{PipelineStageFlags2 as S,AccessFlags2 as A};
                    d.cmd_fill_buffer(cb,draw.sun.raw,u64::from(grid)*4,u64::from(DENSITY_WORDS)*4,0);
                    let ready=vk::MemoryBarrier2::default()
                        .src_stage_mask(S::ALL_TRANSFER).src_access_mask(A::TRANSFER_WRITE)
                        .dst_stage_mask(S::COMPUTE_SHADER | S::FRAGMENT_SHADER)
                        .dst_access_mask(A::SHADER_STORAGE_READ | A::SHADER_STORAGE_WRITE);
                    d.cmd_pipeline_barrier2(cb,&vk::DependencyInfo::default().memory_barriers(&[ready]));
                }
                let mut bound=false;
                for m in &draw.models {
                    let mut info=m.rig[parity];
                    if !m.blockers {info[3]=0;}
                    let n = if info[3]!=0 {m.ranges[parity].detail} else {info[1]};
                    if n==0 || m.parts==0 { continue; }
                    if !bound {
                        d.cmd_bind_pipeline(cb,vk::PipelineBindPoint::COMPUTE,pass);
                        bound=true;
                    }
                    d.cmd_bind_descriptor_sets(cb, vk::PipelineBindPoint::COMPUTE,
                        self.layout,0,&[frame_set,m.set],&[]);
                    let params=m.params((parity*draw.stride/16) as u32);
                    d.cmd_push_constants(cb,self.layout,STAGES,16,bytemuck::bytes_of(&params));
                    d.cmd_push_constants(cb,self.layout,STAGES,80,bytemuck::bytes_of(&info));
                    // The bounded joint cache is independent of lighting.
                    // Even actors beyond it contribute to the same volume.
                    let mut begin=0;
                    while begin<n {
                        let count=(n-begin).min(65535*64/m.parts);
                        d.cmd_push_constants(cb,self.layout,STAGES,96,bytemuck::bytes_of(&[begin,count]));
                        d.cmd_dispatch(cb,(count*m.parts).div_ceil(64),1,1);
                        begin+=count;
                    }
                }
            }
            if draw.mode[parity].load(std::sync::atomic::Ordering::Relaxed)<3 {
                self.fine_light(d,cb,frame_set,parity);
            }
            if any {
                let barrier = vk::BufferMemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                    .src_access_mask(vk::AccessFlags2::SHADER_STORAGE_WRITE)
                    .dst_stage_mask(vk::PipelineStageFlags2::ALL_GRAPHICS|vk::PipelineStageFlags2::COMPUTE_SHADER)
                    .dst_access_mask(vk::AccessFlags2::SHADER_STORAGE_READ)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .buffer(draw.sun.raw)
                    .offset((parity * draw.capacity * 4) as u64)
                    .size((draw.capacity * 4) as u64);
                // Fence only this frame slot. The other parity may still
                // be reading its own sun, sky and lamp samples.
                let words = (draw.capacity * 4) as u64;
                let mut barriers = [barrier; 7];
                let mut count = 1;
                if draw.sun.size > 2 * words {
                    barriers[1].offset += 2 * words;
                    count = 2;
                }
                if draw.sun.size > 4 * words {
                    let slot = words * PROBE_WORDS;
                    barriers[2].offset = 4 * words + parity as u64 * slot;
                    barriers[2].size = slot;
                    barriers[2].dst_stage_mask |= vk::PipelineStageFlags2::FRAGMENT_SHADER;
                    count = 3;
                }
                if let Some(base) = draw.sample_start {
                    barriers[3].offset = base + parity as u64 * RAY_BYTES;
                    barriers[3].size = RAY_BYTES;
                    barriers[4].offset = base - (2-parity as u64)*CORNER_BYTES;
                    let joints=u64::from(draw.joint_range[1])*32;
                    barriers[4].size = CORNER_BYTES;
                    count = 5;
                    if draw.density[parity]!=0 {
                        barriers[count].offset=u64::from(draw.density[parity])*4;
                        barriers[count].size=u64::from(DENSITY_WORDS)*4;
                        count+=1;
                    }
                    if joints>0 {
                        barriers[count].offset = 32*u64::from(draw.joint_range[0])+parity as u64*joints;
                        barriers[count].size = joints;
                        count += 1;
                    }
                }
                d.cmd_pipeline_barrier2(
                    cb,
                    &vk::DependencyInfo::default().buffer_memory_barriers(&barriers[..count]),
                );
            }
        }
    }

    pub fn fine_light(&self, d:&ash::Device,cb:vk::CommandBuffer,frame_set:vk::DescriptorSet,parity:usize) {
        let Some(draw)=self.crowd.as_ref().filter(|d|d.visible(parity))else{return;};
        unsafe{
            // The per-position pass reads each root's visibility and
            // proof of unobstructed sunlight from the lighting pass.
            if let Some(sample) = draw.pipelines.sample {
                if draw.models.iter().any(|m| !m.jobs[parity].is_empty() || m.corners[parity][1]>0) {
                    let barrier = [vk::MemoryBarrier2::default()
                        .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                        .src_access_mask(vk::AccessFlags2::SHADER_STORAGE_WRITE)
                        .dst_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                        .dst_access_mask(vk::AccessFlags2::SHADER_STORAGE_READ)];
                    d.cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().memory_barriers(&barrier));
                }
                for m in &draw.models {
                    let jobs = &m.jobs[parity];
                    if jobs.is_empty() {
                        continue;
                    }
                    d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, sample);
                    d.cmd_bind_descriptor_sets(
                        cb,
                        vk::PipelineBindPoint::COMPUTE,
                        self.layout,
                        0,
                        &[frame_set, m.set],
                        &[],
                    );
                    d.cmd_push_constants(
                        cb,
                        self.layout,
                        STAGES,
                        16,
                        bytemuck::bytes_of(&m.params(jobs.start)),
                    );
                    d.cmd_dispatch(cb, jobs.len() as u32, 1, 1);
                }
            }
            if let Some(pass) = draw.pipelines.corners {
                let mut bound=false;
                for m in &draw.models {
                    let info = m.corners[parity];
                    if info[1] == 0 {continue;}
                    if !bound {
                        d.cmd_bind_pipeline(cb,vk::PipelineBindPoint::COMPUTE,pass);
                        bound=true;
                    }
                    d.cmd_bind_descriptor_sets(cb, vk::PipelineBindPoint::COMPUTE,
                        self.layout, 0, &[frame_set,m.set], &[]);
                    let mut shape = m.params((parity*draw.stride/16) as u32);
                    shape[6] = m.regular.unwrap().first;
                    d.cmd_push_constants(cb,self.layout,STAGES,16,bytemuck::bytes_of(&shape));
                    d.cmd_push_constants(cb,self.layout,STAGES,64,bytemuck::bytes_of(&info));
                    d.cmd_push_constants(cb,self.layout,STAGES,80,bytemuck::bytes_of(&m.rig[parity]));
                    d.cmd_dispatch(cb,info[3],info[1],1);
                }
            }
        }
    }
    pub fn set_mode(&self,parity:usize,mode:u8) {
        if let Some(d)=&self.crowd{d.mode[parity].store(mode,std::sync::atomic::Ordering::Relaxed);}
    }
    pub(crate) fn has_crowd(&self, parity: usize) -> bool {
        self.crowd.as_ref().is_some_and(|draw| draw.visible(parity))
    }
}
