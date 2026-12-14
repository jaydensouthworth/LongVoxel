//! The rig and directional views stay in device-local memory. Two
//! independent ranges in the mapped instance stream match frame fences.
use super::coverage::{Layer, COLOR, SAMPLES};
use super::sun::SunMap;
use super::{BodyRenderer, LightingPipelines, Program, STAGES};
use crate::{
    crowd::{live_capacity, DrawUnit, Frame, Model, PartTransform},
    gpu::{Buffer, Gpu},
};
use anyhow::{ensure, Context, Result};
use ash::vk;
use gpu_allocator::MemoryLocation;
use std::mem::size_of;

struct Pipelines {
    detail: LightingPipelines,
    distant: LightingPipelines,
    ground: vk::Pipeline,
    light: vk::Pipeline,
    contact: Option<(vk::Pipeline, LightingPipelines, vk::Pipeline)>,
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
        let detail = lit(Program::Crowd)?;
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
        let light =
            match BodyRenderer::compute(&gpu.compiler(), layout, crate::shaders::CROWD_LIGHT, None)
            {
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
            contact: None,
            resolve: None,
        };
        if let Some(layer) = layer {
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
            let contact = (|| -> Result<_> {
                let cast = BodyRenderer::surface(
                    &gpu.compiler(),
                    layout,
                    format,
                    depth,
                    Program::CrowdCast,
                    None,
                )?;
                let receive = lit(Program::CrowdReceive)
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
        unsafe {
            d.destroy_pipeline(self.ground, None);
            d.destroy_pipeline(self.light, None);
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
}

struct Slice {
    indices: std::ops::Range<u32>,
    first: u32,
    count: u32,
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

struct Resident {
    buffer: Buffer,
    set: vk::DescriptorSet,
    vertex_offset: u64,
    index_offset: u64,
    count: u32,
    fine_start: u32,
    center_y: f32,
    radius: f32,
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
    ) -> Result<Self> {
        let [pose, images, vertices, indices] = source.buffers();
        let vertex_offset = (pose.len() + images.len()) as u64;
        let index_offset = vertex_offset + vertices.len() as u64;
        let bytes = source.bytes();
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
        if let Err(error) =
            gpu.upload_to_buffer(&buffer, 0, &[pose, images, vertices, indices].concat())
        {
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
                .range(images.len() as u64)],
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
            parts: source.part_count() as u32,
            painted: source.painted,
            phases: source.view_phases() as u32,
            extent: [source.half_size().x, source.half_size().y],
            ranges: Default::default(),
            sections: source.sections.clone(),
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
    contact: Option<SunMap>,
    pub(super) layer: Option<Layer>,
    pool: vk::DescriptorPool,
    models: Vec<Resident>,
    pipelines: Pipelines,
    visible: [bool; 2],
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
        let sun = match gpu.create_buffer(
            "crowd-sun",
            (2 * capacity
                * if sources.iter().any(|m| m.painted) {
                    8
                } else {
                    4
                }) as u64,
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
                contact,
                layer,
                pool,
                models,
                pipelines,
                visible: [false; 2],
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
            };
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
        let mut n = 0;
        for (model, groups) in self.models.iter_mut().zip(frame.components()) {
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
            for (parts, draws) in model.sections.iter().zip(groups) {
                for level in 0..2 {
                    let placements = &draws[level];
                    if placements.is_empty() {
                        continue;
                    }
                    ensure!(!parts[level].is_empty(), "missing component geometry");
                    lists[level].push(Slice {
                        indices: parts[level].clone(),
                        first: n,
                        count: placements.len() as u32,
                    });
                    for selected in placements {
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
                        dst[offset..offset + 16].copy_from_slice(bytemuck::bytes_of(&data));
                        dst[offset + 16..offset + 64]
                            .copy_from_slice(bytemuck::bytes_of(&selected.transform));
                        n += 1;
                    }
                }
            }
        }
        debug_assert!(start + n as usize * 64 <= end);
        self.visible[parity] = true;
        self.sight[parity] = frame.sight;
        self.span[parity] = frame.span;
        Ok(())
    }

    pub(super) fn visible(&self, parity: usize) -> bool {
        self.visible[parity]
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
                    if !sun_up {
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
        let lit = bodies.point_lights[parity];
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
            for m in &self.models {
                let Range {
                    first,
                    refined,
                    detail,
                    assembled,
                    distant,
                } = m.ranges[parity];
                let slices = &m.slices[parity];
                if detail + distant == 0 && slices.iter().all(Vec::is_empty) {
                    continue;
                }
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
                if !multisampled && bodies.sun_up[parity] && detail + distant > 0 {
                    d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::GRAPHICS, ground);
                    d.cmd_draw(cb, 4, detail + distant, 0, first);
                }
                if !multisampled && self.layer.is_some() {
                    continue;
                }
                let regular = detail - assembled;
                if regular > 0 || !m.sections.is_empty() {
                    let ordinary = self.pipelines.detail.get(lit);
                    d.cmd_bind_vertex_buffers(cb, 0, &[m.buffer.raw], &[m.vertex_offset]);
                    d.cmd_bind_index_buffer(
                        cb,
                        m.buffer.raw,
                        m.index_offset,
                        vk::IndexType::UINT32,
                    );
                    if refined != 0 || !slices[1].is_empty() {
                        let receive = match &self.pipelines.contact {
                            Some((_, lit_pass, _)) => lit_pass.get(lit),
                            _ => ordinary,
                        };
                        d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::GRAPHICS, receive);
                        if refined != 0 {
                            d.cmd_draw_indexed(
                                cb,
                                m.count - m.fine_start,
                                refined,
                                m.fine_start,
                                0,
                                first,
                            );
                        }
                        for draw in &slices[1] {
                            draw.draw(d, cb);
                        }
                    }
                    if regular > refined || !slices[0].is_empty() {
                        d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::GRAPHICS, ordinary);
                        let base = if m.fine_start == 0 {
                            m.count
                        } else {
                            m.fine_start
                        };
                        if regular > refined {
                            d.cmd_draw_indexed(cb, base, regular - refined, 0, 0, first + refined);
                        }
                        for draw in &slices[0] {
                            draw.draw(d, cb);
                        }
                    }
                }
                if distant > 0 {
                    d.cmd_bind_pipeline(
                        cb,
                        vk::PipelineBindPoint::GRAPHICS,
                        self.pipelines.distant.get(lit),
                    );
                    d.cmd_draw(cb, 4, distant, 0, first + detail);
                }
            }
        }
        if !multisampled {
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

    // Runs alongside the main ray pass. No dependencies on its images.
    pub(crate) fn record_formation_light(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        frame_set: vk::DescriptorSet,
        parity: usize,
    ) {
        let Some(draw) = self.crowd.as_ref().filter(|draw| draw.visible(parity)) else {
            return;
        };
        let mut any = false;
        unsafe {
            for m in &draw.models {
                let range = m.ranges[parity];
                let samples = if m.painted {
                    range.detail + range.distant
                } else {
                    range.detail
                };
                if samples == 0 {
                    continue;
                }
                if !any {
                    d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, draw.pipelines.light);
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
                let mut start = 0;
                while start < samples {
                    // The view path tests sunlight in its vertex stage.
                    // Share one workgroup among four distant sky probes.
                    let distant = start >= range.detail;
                    let per_group = if distant { 4 } else { 1 };
                    let limit = if distant { samples } else { range.detail };
                    let count = (limit - start).min(65535 * per_group);
                    let mut params = m.params(range.first + start);
                    params[6] = if distant { count } else { 0 };
                    d.cmd_push_constants(cb, self.layout, STAGES, 16, bytemuck::bytes_of(&params));
                    d.cmd_dispatch(cb, count.div_ceil(per_group), 1, 1);
                    start += count;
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
                // Same frame slot in both streams. Other parity may
                // still be reading its sunlight and sky samples.
                let mut barriers = [barrier; 2];
                let count = if draw.sun.size > (draw.capacity * 8) as u64 {
                    barriers[1].offset += draw.sun.size / 2;
                    2
                } else {
                    1
                };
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
