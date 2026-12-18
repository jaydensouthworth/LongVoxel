//! The rig and directional views stay in device-local memory. Two
//! independent ranges in the mapped instance stream match frame fences.
use super::coverage::{Layer, COLOR, SAMPLES};
use super::sun::SunMap;
use super::{BodyRenderer, LightingPipelines, Program, STAGES};
use crate::{
    crowd::{live_capacity, DrawUnit, Frame, Model, PartTransform, SunPoints},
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
    distant: LightingPipelines,
    ground: vk::Pipeline,
    light: LightingPipelines,
    sample: Option<vk::Pipeline>,
    depth: Option<vk::Pipeline>,
    contact: Option<(vk::Pipeline, CrowdPipelines, vk::Pipeline)>,
    resolve: Option<vk::Pipeline>,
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
            layout,
            format,
            depth,
            Program::Footprint,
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
            distant,
            ground,
            light,
            sample: None,
            contact: None,
            depth: None,
            resolve: None,
        };
        if let Some(layer) = layer {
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
                Ok(p) => out.resolve = Some(p),
                Err(e) => {
                    out.destroy(&gpu.device);
                    return Err(e);
                }
            }
        }
        if refined {
            match BodyRenderer::compute(&gpu.compiler(), layout, crate::shaders::CROWD_SAMPLE, None)
            {
                Ok(p) => out.sample = Some(p),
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
                    layout,
                    format,
                    depth,
                    Program::LiveGround,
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
        self.distant.destroy(d);
        self.light.destroy(d);
        unsafe {
            d.destroy_pipeline(self.ground, None);
            if let Some(sample) = self.sample {
                d.destroy_pipeline(sample, None);
            }
            if let Some(depth) = self.depth {
                d.destroy_pipeline(depth, None);
            }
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
    fade: bool,
}

struct Slice {
    indices: std::ops::Range<u32>,
    first: u32,
    count: u32,
    fade: bool,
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
const RAY_WORDS: u32 = 16384;
const PROBE_WORDS: u64 = 1 + 2 * 8 + 1; // lamp count, eight leaf/mask pairs, previous sun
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
        // The low 16 bits address the actor in either parity. Bit 31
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
        first << 16
    }
}

#[test]
fn packed_sun_jobs_keep_the_actor_profile_and_fit_the_unused_stream() {
    let mut data = [0xff; 256];
    let mut jobs = RayJobs::new(64, 192, 1, 512);
    let one = SunPoints {
        first: 500,
        count: 53,
    };
    assert_eq!(jobs.next(), 4);
    for (n, actor) in [0, 0x8000ffff].into_iter().enumerate() {
        let key = actor | jobs.schedule(&mut data, 3, one);
        assert_eq!(key & 0x8000ffff, actor);
        assert_eq!((key >> 16) & 32767, 1 + 2 * n as u32);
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
    buffer: Buffer,
    set: vk::DescriptorSet,
    vertex_offset: u64,
    index_offset: u64,
    count: u32,
    fine_start: u32,
    center_y: f32,
    radius: f32,
    cull_radius: f32,
    parts: u32,
    painted: bool,
    phases: u32,
    extent: [f32; 2],
    ranges: [Range; 2],
    sections: Vec<crate::crowd::Sections>,
    slices: [[Vec<Slice>; 2]; 2],
}

impl Resident {
    fn params(&self, first: u32) -> [u32; 7] {
        [
            self.center_y.to_bits(),
            self.radius.to_bits(),
            self.parts | (u32::from(self.painted) << 31),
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
        let vertex_offset = (pose.len() + images.len()) as u64;
        let index_offset = vertex_offset + vertices.len() as u64;
        let (point_table, points) = if cache {
            source.sun_points(gpu.props.limits.max_storage_buffer_range as usize)
        } else {
            (Vec::new(), Vec::new())
        };
        let extra: &[u8] = bytemuck::cast_slice(&point_table);
        // Views starts at the paint atlas. Extend it to the tail only
        // for a component library with packed samples and vertex ranks.
        let bytes = source.bytes() + extra.len();
        let view_bytes = if extra.is_empty() {
            images.len()
        } else {
            bytes - pose.len()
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
            &[pose, images, vertices, indices, extra].concat(),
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
                .range(pose.len() as u64)],
            [vk::DescriptorBufferInfo::default()
                .buffer(buffer.raw)
                .offset(pose.len() as u64)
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
            vertex_offset,
            index_offset,
            count: (indices.len() / size_of::<u32>()) as u32,
            fine_start: source.fine_start(),
            center_y: source.center_y(),
            radius: source.radius(),
            cull_radius: source.cull_radius(),
            parts: source.part_count() as u32,
            painted: source.painted,
            phases: source.view_phases() as u32,
            extent: [source.half_size().x, source.half_size().y],
            ranges: Default::default(),
            sections: source.sections.clone(),
            points,
            jobs: Default::default(),
            slices: Default::default(),
        })
    }
}

pub(super) struct CrowdDraw {
    capacity: usize,
    live_parts: usize,
    stride: usize,
    offset: [u32; 2],
    // Address of the first assembled figure, centre and probe extents.
    roots: Vec<[u32; 4]>,
    instances: Buffer,
    sun: Buffer,
    sample_start: Option<u64>,
    contact: Option<SunMap>,
    pub(super) layer: Option<Layer>,
    pool: vk::DescriptorPool,
    models: Vec<Resident>,
    pipelines: Pipelines,
    visible: [bool; 2],
    reduce_depth: [bool; 2],
    sight: [[f32; 5]; 2],
    span: [f32; 2],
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
            vk::BufferUsageFlags::STORAGE_BUFFER,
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
        let cache = all <= 65536
            && light_bytes > all * 8
            && sources
                .iter()
                .any(|m| !m.sections.is_empty() && m.painted && m.has_refinement())
            && light_bytes + 2 * RAY_BYTES <= u64::from(gpu.props.limits.max_storage_buffer_range);
        let sample_start = cache.then_some(light_bytes);
        let light_bytes = light_bytes + if cache { 2 * RAY_BYTES } else { 0 };
        let sun = match gpu.create_buffer(
            "crowd-sun",
            light_bytes,
            vk::BufferUsageFlags::STORAGE_BUFFER,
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
                descriptor_count: n,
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
        let mut models = Vec::with_capacity(sources.len());
        let mut contact = None;
        let mut layer = None;
        let init = (|| -> Result<Pipelines> {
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
            }
            for (source, set) in sources.iter().zip(sets) {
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
                    &instances,
                    unit_bytes as u64,
                    &sun,
                    set,
                    source,
                    cache,
                )?);
            }
            if sources.iter().any(|m| m.painted) {
                layer = Layer::new(gpu, &bodies.depth)?;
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
                capacity,
                live_parts,
                stride,
                offset: [0; 2],
                roots: vec![[0; 4]; sources.len()],
                instances,
                sun,
                sample_start,
                contact,
                layer,
                pool,
                models,
                pipelines,
                visible: [false; 2],
                reduce_depth: [false; 2],
                sight: [[0.; 5]; 2],
                span: [0.; 2],
            }),
            Err(error) => {
                unsafe {
                    gpu.device.destroy_descriptor_pool(pool, None);
                }
                if let Some(layer) = layer {
                    layer.destroy(gpu);
                }
                if let Some(map) = contact {
                    map.destroy(gpu);
                }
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
            model.ranges[parity] = Range {
                first: first as u32,
                refined: (refined.len() / bytes) as u32,
                detail: ((refined.len() + near.len() + assembled.len()) / bytes) as u32,
                assembled: (assembled.len() / bytes) as u32,
                distant: (far.len() / bytes) as u32,
                fade: frame.regular_fade(i),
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
            for data in [refined, near, assembled, far] {
                let start = first * bytes;
                dst[start..start + data.len()].copy_from_slice(data);
                first += data.len() / bytes;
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
        let start = at + poses.len();
        // Put profiles at the other end of this frame's pool. Each
        // occupies one slot. Plain placements keep the same layout.
        let end = at + self.stride - frame.profiles.len() * 64;
        let profile_base = ((parity * self.stride + end - at) / 16) as u32;
        let (spare, slot) = match self.sample_start {
            Some(base) => (
                self.live_parts - frame.posed_parts(),
                base + parity as u64 * RAY_BYTES,
            ),
            None => (0, 0),
        };
        let mut jobs = RayJobs::new(2 * self.capacity * bytes, end, spare, slot);
        let mut n = 0;
        for (model, groups) in self.models.iter_mut().zip(frame.components()) {
            model.jobs[parity] = jobs.next()..jobs.next();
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
                    // Only pieces which might cross the sight line, or
                    // which are changing over to their distant view,
                    // need the expensive programmable mask. Those go
                    // after the rest of their surface, so that a
                    // surface is two draws at most: taken in the order
                    // they came, a few such figures among many cut
                    // every surface into a run for each, a draw and a
                    // change of pipeline apiece. (`o` of LV_CROWD_SKIP
                    // keeps the order they came in, to measure by.)
                    let mut push = |first: u32, end: u32, fade| {
                        lists[level].push(Slice {
                            indices: parts[level].clone(),
                            first,
                            count: end - first,
                            fade,
                        });
                    };
                    let turns: &[Option<bool>] = if kept_order() { &[None] } else { &[Some(false), Some(true)] };
                    for &turn in turns {
                        let mut first = n;
                        let mut fade = turn.unwrap_or(false);
                        for selected in placements {
                            // (Asked of every piece, whether or not
                            // anything stands in the line of sight this
                            // frame: a figure changing over to its
                            // distant view is drawn on a share of the
                            // samples as well.)
                            let active = frame.component_fade(selected.source, selected.instance);
                            match turn {
                                Some(wanted) if active != wanted => continue,
                                None if n != first && active != fade => {
                                    push(first, n, fade);
                                    first = n;
                                }
                                _ => {}
                            }
                            fade = active;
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
                            if level == 1 && selected.probe && !model.points.is_empty() {
                                data[0] |= jobs.schedule(
                                    dst,
                                    self.offset[parity] + 4 * n,
                                    model.points[section],
                                );
                            }
                            dst[offset..offset + 16].copy_from_slice(bytemuck::bytes_of(&data));
                            dst[offset + 16..offset + 64]
                                .copy_from_slice(bytemuck::bytes_of(&selected.transform));
                            n += 1;
                        }
                        if n != first {
                            push(first, n, fade);
                        }
                    }
                }
            }
            model.jobs[parity].end = jobs.next();
        }
        debug_assert!(start + n as usize * 64 <= jobs.begin);
        // At small counts the full-screen reduction costs more than
        // it saves. Only painted units have a sky visibility record.
        self.reduce_depth[parity] = painted >= 64;
        self.visible[parity] = true;
        self.sight[parity] = frame.sight;
        self.span[parity] = frame.span;
        Ok(())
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
    /// Among the city market stalls at 2560x1440, 151 meshes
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
            if range.refined == 0 && m.slices[parity][1].is_empty() {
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
                if range.refined > 0 {
                    d.cmd_draw_indexed(
                        cb,
                        m.count - m.fine_start,
                        range.refined,
                        m.fine_start,
                        0,
                        range.first,
                    );
                }
                for draw in &m.slices[parity][1] {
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
    ) {
        let layout = bodies.layout;
        let lit = bodies.point_lights[parity] && !Self::skip('p');
        let ground = if !multisampled
            && bodies.sun_up[parity]
            && self
                .models
                .iter()
                .any(|m| m.ranges[parity].refined > 0 || !m.slices[parity][1].is_empty())
        {
            self.pipelines.contact.as_ref().map(|p| p.2)
        } else {
            None
        }
        .unwrap_or(self.pipelines.ground);
        unsafe {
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
                        d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::GRAPHICS, ground);
                        bound = true;
                    }
                    place(m);
                    d.cmd_draw(cb, 4, detail + distant, 0, first);
                }
            }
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
                    for (masked, pass, level) in [
                        (false, receive, 1),
                        (false, ordinary, 0),
                        (true, receive, 1),
                        (true, ordinary, 0),
                    ] {
                        let mut bound = false;
                        for m in &self.models {
                            let Range {
                                first,
                                refined,
                                detail,
                                assembled,
                                fade,
                                ..
                            } = m.ranges[parity];
                            let regular = detail - assembled;
                            if regular == 0 && m.sections.is_empty() {
                                continue;
                            }
                            // (whole figures: the fine geometry of the
                            // nearest with the near pieces, the rest
                            // with the ordinary ones)
                            let whole = if level == 1 {
                                (refined != 0).then(|| Slice {
                                    indices: m.fine_start..m.count,
                                    first,
                                    count: refined,
                                    fade,
                                })
                            } else {
                                (regular > refined).then(|| Slice {
                                    indices: 0..if m.fine_start == 0 {
                                        m.count
                                    } else {
                                        m.fine_start
                                    },
                                    first: first + refined,
                                    count: regular - refined,
                                    fade,
                                })
                            };
                            let mut slices = whole
                                .iter()
                                .chain(&m.slices[parity][level])
                                .filter(|slice| slice.fade == masked)
                                .peekable();
                            if slices.peek().is_none() {
                                continue;
                            }
                            if !bound {
                                d.cmd_bind_pipeline(
                                    cb,
                                    vk::PipelineBindPoint::GRAPHICS,
                                    pass.get(lit, masked),
                                );
                                bound = true;
                            }
                            place(m);
                            d.cmd_bind_vertex_buffers(cb, 0, &[m.buffer.raw], &[m.vertex_offset]);
                            d.cmd_bind_index_buffer(
                                cb,
                                m.buffer.raw,
                                m.index_offset,
                                vk::IndexType::UINT32,
                            );
                            for slice in slices {
                                slice.draw(d, cb);
                            }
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
        if !multisampled && !Self::skip('r') {
            if let (Some(layer), Some(resolve)) = (&self.layer, self.pipelines.resolve) {
                layer.overlay(d, cb, resolve, pass, self.span[parity]);
            }
        }
    }

    pub(super) fn destroy(self, gpu: &mut Gpu) {
        self.pipelines.destroy(&gpu.device);
        if let Some(layer) = self.layer {
            layer.destroy(gpu);
        }
        unsafe {
            gpu.device.destroy_descriptor_pool(self.pool, None);
        }
        if let Some(map) = self.contact {
            map.destroy(gpu);
        }
        gpu.destroy_buffer(self.instances);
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
        let Some(draw) = self.crowd.as_ref().filter(|draw| draw.visible(parity) && !CrowdDraw::skip('l')) else {
            return;
        };
        let depth = draw.pipelines.depth.filter(|_| draw.reduce_depth[parity]);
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
            // Each dispatch writes separate words. Neither it nor the
            // vertex fallback needs any other actor lighting as input.
            if let Some(sample) = draw.pipelines.sample {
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
            if any {
                let barrier = vk::BufferMemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                    .src_access_mask(vk::AccessFlags2::SHADER_STORAGE_WRITE)
                    .dst_stage_mask(vk::PipelineStageFlags2::VERTEX_SHADER)
                    .dst_access_mask(vk::AccessFlags2::SHADER_STORAGE_READ)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .buffer(draw.sun.raw)
                    .offset((parity * draw.capacity * 4) as u64)
                    .size((draw.capacity * 4) as u64);
                // Fence only this frame slot. The other parity may still
                // be reading its own sun, sky and lamp samples.
                let words = (draw.capacity * 4) as u64;
                let mut barriers = [barrier; 4];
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
                    count = 4;
                }
                d.cmd_pipeline_barrier2(
                    cb,
                    &vk::DependencyInfo::default().buffer_memory_barriers(&barriers[..count]),
                );
            }
        }
    }

    pub(crate) fn has_crowd(&self, parity: usize) -> bool {
        self.crowd.as_ref().is_some_and(|draw| draw.visible(parity))
    }
}
