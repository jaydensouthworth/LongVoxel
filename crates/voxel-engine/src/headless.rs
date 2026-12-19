//! Headless wrapper over TraceRenderer: record → wait → readback → PNG.

use crate::effects::Effects;
use crate::gpu::{Buffer, Gpu, Image};
use crate::bodies::{BodyInstance, BodyRenderer};
use crate::gas::{GasPuff, GasRenderer, GasView, OverFrame};
use crate::sheet::{SheetRenderer, SheetTile};
use crate::particles::{ParticleFrame, ParticleRenderer};
use crate::renderer::{PassTimes, TraceRenderer};
use crate::types::FrameSetup;
use crate::overlay::{Overlay, OverlayRenderer};
use anyhow::{Context as _, Result};
use ash::vk;
use gpu_allocator::MemoryLocation;


// Temporary conformance adapter: the same two queues as a windowed frame.
fn check_wave(gpu:&Gpu,record:impl FnOnce(&ash::Device,vk::CommandBuffer,vk::CommandBuffer,vk::CommandBuffer,vk::CommandBuffer))->Result<()> {
    let Some((queue,pool))=gpu.wave else{return gpu.one_shot(|d,cb|record(d,cb,cb,cb,cb));};
    let d=&gpu.device;
    unsafe {
        let add=|pool|->Result<vk::CommandBuffer>{
            let cb=d.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(pool)
                .level(vk::CommandBufferLevel::PRIMARY).command_buffer_count(1))?[0];
            d.begin_command_buffer(cb,&vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT))?;
            Ok(cb)
        };
        let warm=add(gpu.cmd_pool)?;
        let scene=add(pool)?;
        let vis=add(gpu.cmd_pool)?;
        let sem=||d.create_semaphore(&vk::SemaphoreCreateInfo::default(),None);
        let ready=sem()?;
        let done=sem()?;
        gpu.one_shot(|d,post|{
            record(d,warm,scene,vis,post);
            for cb in [warm,scene,vis]{d.end_command_buffer(cb).unwrap();}
            let sema=|s|vk::SemaphoreSubmitInfo::default().semaphore(s).stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS);
            let issue=|q,b,src:&[vk::SemaphoreSubmitInfo],dst:&[vk::SemaphoreSubmitInfo]|{
                d.queue_submit2(q,&[vk::SubmitInfo2::default().command_buffer_infos(&[vk::CommandBufferSubmitInfo::default().command_buffer(b)])
                    .wait_semaphore_infos(src).signal_semaphore_infos(dst)], vk::Fence::null()).unwrap();
            };
            issue(gpu.queue,warm,&[],&[sema(ready)]);
            issue(queue,scene,&[sema(ready)],&[sema(done)]);
            issue(gpu.queue,vis,&[],&[]);
            d.queue_submit2(gpu.queue,&[vk::SubmitInfo2::default().wait_semaphore_infos(&[sema(done)])],vk::Fence::null()).unwrap();
        })?;
        d.free_command_buffers(gpu.cmd_pool,&[warm,vis]);
        d.free_command_buffers(pool,&[scene]);
        for s in [ready,done]{d.destroy_semaphore(s,None);}
    }
    Ok(())
}

pub struct HeadlessRenderer {
    pub inner: TraceRenderer,
    readback: Buffer,
    /// What the scene has to draw over each frame.
    effects: Effects,
    particles: ParticleRenderer,
    bodies: BodyRenderer,
    gas: GasRenderer,
    gas_list: Vec<GasPuff>,
    sheet: SheetRenderer,
    sheet_list: Vec<SheetTile>,
    /// What the liquid lying in sheets is (the scene's table).
    pub sheet_material: u8,
    /// The bodies to draw over the next frame (see `set_bodies`).
    body_list: Vec<BodyInstance>,
    mesh_frame_ready: bool,
    crowd_frame_ready: bool,
    /// The frame with its effects drawn over it, when it had any (the
    /// renderer's own output is also its history, and must stay clean).
    present: Image,
    hud: Option<OverlayRenderer>,
    detail: Option<crate::screen::Detail>,
    strength: f32,
    overlaid: bool,
    frames: u64,
}

const HDR: vk::Format = vk::Format::R16G16B16A16_SFLOAT;

fn layout_change(
    d: &ash::Device,
    cb: vk::CommandBuffer,
    image: vk::Image,
    from: (vk::ImageLayout, vk::PipelineStageFlags2, vk::AccessFlags2),
    to: (vk::ImageLayout, vk::PipelineStageFlags2, vk::AccessFlags2),
) {
    let b = [vk::ImageMemoryBarrier2::default()
        .old_layout(from.0)
        .src_stage_mask(from.1)
        .src_access_mask(from.2)
        .new_layout(to.0)
        .dst_stage_mask(to.1)
        .dst_access_mask(to.2)
        .image(image)
        .subresource_range(vk::ImageSubresourceRange {
            aspect_mask: vk::ImageAspectFlags::COLOR,
            base_mip_level: 0,
            level_count: 1,
            base_array_layer: 0,
            layer_count: 1,
        })];
    unsafe { d.cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().image_memory_barriers(&b)) };
}

/// Copy the frame to `present` and draw over it there what is drawn over
/// a frame (`over`: bodies, gases, particles), if there is anything.
fn overlay(
    d: &ash::Device,
    cb: vk::CommandBuffer,
    frame: vk::Image,
    extent: vk::Extent2D,
    present: &Image,
    over: &OverFrame,
    hud: Option<&OverlayRenderer>,
    detail: Option<(&crate::screen::Detail, f32)>,
    dset: vk::DescriptorSet,
    parity: usize,
    mark: &dyn Fn(u32),
) {
    use vk::{AccessFlags2 as A, ImageLayout as L, PipelineStageFlags2 as S};
    let effects = over.any(parity);
    let hud = hud.filter(|h| h.has_draws(0));
    if !effects && hud.is_none() && detail.is_none() { return; }
    if !effects { mark(3); }
    if effects {
        over.record_layer(d, cb, dset, parity);
        mark(0);
    }
    let area = vk::Rect2D {
        offset: vk::Offset2D::default(),
        extent,
    };
    if let Some((pass, strength)) = detail {
        let color = (L::COLOR_ATTACHMENT_OPTIMAL, S::COLOR_ATTACHMENT_OUTPUT,
            A::COLOR_ATTACHMENT_READ | A::COLOR_ATTACHMENT_WRITE);
        layout_change(d, cb, present.raw, (L::UNDEFINED, S::NONE, A::NONE), color);
        pass.record(d, cb, dset, present.view, area, strength);
        if effects || hud.is_some() {
            layout_change(d, cb, present.raw, color, color);
        }
    } else {
        let layers = vk::ImageSubresourceLayers {
            aspect_mask: vk::ImageAspectFlags::COLOR,
            mip_level: 0,
            base_array_layer: 0,
            layer_count: 1,
        };
        layout_change(d, cb, present.raw, (L::UNDEFINED, S::NONE, A::NONE), (L::TRANSFER_DST_OPTIMAL, S::COPY, A::TRANSFER_WRITE));
        unsafe {
            d.cmd_copy_image(
                cb,
                frame,
                L::GENERAL,
                present.raw,
                L::TRANSFER_DST_OPTIMAL,
                &[vk::ImageCopy {
                    src_subresource: layers,
                    src_offset: vk::Offset3D::default(),
                    dst_subresource: layers,
                    dst_offset: vk::Offset3D::default(),
                    extent: extent.into(),
                }],
            );
        }
        layout_change(
            d,
            cb,
            present.raw,
            (L::TRANSFER_DST_OPTIMAL, S::COPY, A::TRANSFER_WRITE),
            (L::COLOR_ATTACHMENT_OPTIMAL, S::COLOR_ATTACHMENT_OUTPUT, A::COLOR_ATTACHMENT_READ | A::COLOR_ATTACHMENT_WRITE),
        );
    }
    if effects { over.record(d, cb, dset, parity, present.view, area, mark); }
    if let Some(hud) = hud {
        if effects {
            mark(3);
            layout_change(d, cb, present.raw,
                (L::COLOR_ATTACHMENT_OPTIMAL, S::COLOR_ATTACHMENT_OUTPUT, A::COLOR_ATTACHMENT_WRITE),
                (L::COLOR_ATTACHMENT_OPTIMAL, S::COLOR_ATTACHMENT_OUTPUT, A::COLOR_ATTACHMENT_READ | A::COLOR_ATTACHMENT_WRITE));
        }
        hud.record(d, cb, present.view, area, 0);
    }
    layout_change(
        d,
        cb,
        present.raw,
        (L::COLOR_ATTACHMENT_OPTIMAL, S::COLOR_ATTACHMENT_OUTPUT, A::COLOR_ATTACHMENT_WRITE),
        (L::TRANSFER_SRC_OPTIMAL, S::COPY, A::TRANSFER_READ),
    );
}

impl HeadlessRenderer {
    pub fn new(gpu: &mut Gpu, width: u32, height: u32) -> Result<Self> {
        Self::with_material_pairs(gpu, width, height, true)
    }

    /// Specialize for the material layout of the world bound to this renderer.
    pub fn for_world(gpu: &mut Gpu, width: u32, height: u32, world: &crate::gpu_world::GpuWorld) -> Result<Self> {
        Self::with_material_pairs(gpu, width, height, world.material_pairs)
    }

    fn with_material_pairs(gpu: &mut Gpu, width: u32, height: u32, material_pairs: bool) -> Result<Self> {
        let inner = TraceRenderer::with_material_pairs(gpu, width, height, material_pairs)?;
        let readback = gpu.create_buffer(
            "hl-readback",
            (width as u64) * (height as u64) * 8,
            vk::BufferUsageFlags::TRANSFER_DST,
            MemoryLocation::GpuToCpu,
        )?;
        let bodies = BodyRenderer::new(gpu, inner.set_layout(), HDR, vk::Extent2D { width, height })?;
        let gas = GasRenderer::new(gpu, inner.gas_image(), inner.set_layout(), (width, height), HDR, bodies.depth_view())?;
        let particles = ParticleRenderer::new(gpu, inner.set_layout(), gas.set_layout(), HDR)?;
        let (sheet_top, sheet_map) = inner.sheet_images();
        let sheet = SheetRenderer::new(gpu, sheet_top, sheet_map)?;
        let present = gpu.create_storage_image(
            "hl-present",
            width,
            height,
            HDR,
            vk::ImageUsageFlags::COLOR_ATTACHMENT
                | vk::ImageUsageFlags::TRANSFER_SRC
                | vk::ImageUsageFlags::TRANSFER_DST,
        )?;
        Ok(Self {
            inner,
            readback,
            effects: Effects::default(),
            particles,
            bodies,
            gas,
            gas_list: Vec::new(),
            sheet,
            sheet_list: Vec::new(),
            sheet_material: 0,
            body_list: Vec::new(),
            mesh_frame_ready: false,
            crowd_frame_ready: false,
            present,
            hud: None,
            detail: None, strength: 0.,
            overlaid: false,
            frames: 0,
        })
    }

    /// Adjust display detail at the same native resolution as the viewer.
    /// A zero amount bypasses the pass and keeps the original readback.
    pub fn set_sharpness(&mut self, gpu: &Gpu, strength: f32) -> Result<()> {
        anyhow::ensure!((0.0..=1.0).contains(&strength), "sharpness must be in 0..1");
        if strength > 0. && self.detail.is_none() {
            self.detail = Some(crate::screen::Detail::new(gpu, self.inner.set_layout(), HDR)?);
        }
        self.inner.set_reconstruction(strength > 0.);
        self.strength = strength;
        Ok(())
    }

    /// What the scene has to draw over each frame (see `effects.rs`).
    /// (After the renderer has its environment: see
    /// `TraceRenderer::set_effects`.)
    pub fn set_effects(&mut self, gpu: &mut Gpu, effects: Effects) -> Result<()> {
        self.inner.set_effects(gpu, &effects)?;
        self.effects = effects;
        Ok(())
    }

    /// Move this renderer's emission state to match a reordered effects list.
    /// Call after installing the new effects and before rendering their first frame.
    pub fn remap_emitters(&mut self, old_to_new: &[Option<usize>]) -> Result<()> {
        self.particles.remap_emitters(old_to_new, self.effects.emitters.len())
    }

    /// The models bodies are drawn from (see `BodyRenderer::set_models`).
    pub fn set_body_models(&mut self, models: &[([u32; 3], &[u8])]) -> Result<()> {
        self.bodies.set_models(models)
    }

    /// The world's prefabs, for bodies that are one (see
    /// `BodyRenderer::set_prefabs`).
    pub fn set_body_prefabs(&mut self, gpu: &mut Gpu, table: &crate::world::PrefabTable) -> Result<()> {
        self.bodies.set_prefabs(gpu, table)
    }

    /// A model made at run time (see `BodyRenderer::set_dynamic`).
    pub fn set_body_model(&mut self, slot: usize, dims: [u32; 3], mats: &[u8]) -> Result<u32> {
        self.bodies.set_dynamic(slot, dims, mats)
    }

    /// The bodies to draw over the frames from now on.
    pub fn set_bodies(&mut self, bodies: Vec<BodyInstance>) {
        self.body_list = bodies;
    }

    /// Install the triangle table used by subsequent mesh frames.
    pub fn set_meshes(&mut self, gpu: &mut Gpu, meshes: &[&crate::mesh::Geometry], joints: usize) -> Result<()> {
        self.bodies.set_meshes(gpu, meshes, joints)?;
        self.mesh_frame_ready = false;
        Ok(())
    }

    /// Poses are relative to this camera. They apply to the next frame only.
    pub fn set_mesh_frame(&mut self, frame: &crate::mesh::Frame) -> Result<()> {
        self.bodies.upload_meshes(self.inner.next_parity(), frame)?;
        self.mesh_frame_ready = true;
        Ok(())
    }

    /// Install the same shared crowd table as the viewer.
    pub fn set_crowd(&mut self, gpu: &mut Gpu, models: &[crate::crowd::Model], units: usize) -> Result<()> {
        self.bodies.set_crowd(gpu, models, units)?;
        self.crowd_frame_ready = false;
        Ok(())
    }

    /// Stage visible units for the next frame only.
    pub fn set_crowd_frame(&mut self, frame: &crate::crowd::Frame) -> Result<()> {
        self.bodies.upload_crowd(self.inner.next_parity(), frame)?;
        self.crowd_frame_ready = true;
        Ok(())
    }

    fn prepare_actor_frame(&mut self) -> Result<()> {
        let parity = self.inner.next_parity();
        if !std::mem::take(&mut self.crowd_frame_ready) && self.bodies.has_crowd(parity) {
            self.bodies.upload_crowd(parity, &crate::crowd::Frame::default())?;
        }
        if !std::mem::take(&mut self.mesh_frame_ready) && self.bodies.has_meshes(parity) {
            self.bodies.upload_meshes(parity, &crate::mesh::Frame::default())?;
        }
        Ok(())
    }

    /// The gases to draw over the frames from now on: the grids of them
    /// there are (see `GasPuff`).
    pub fn set_gases(&mut self, puffs: Vec<GasPuff>) {
        self.gas_list = puffs;
    }

    /// The tiles of liquid lying in sheets to draw from now on.
    pub fn set_sheets(&mut self, tiles: Vec<SheetTile>) {
        self.sheet_list = tiles;
    }

    fn draws(&mut self, setup: &FrameSetup, eye: [f64; 3]) -> Result<ParticleFrame> {
        let draws = self.particles.prepare(
            self.inner.next_parity(),
            &self.effects,
            &setup.camera,
            eye,
            self.inner.width as f32 / self.inner.height as f32,
            setup.time_s,
            self.inner.wind_speed(),
            setup.clearance_vox * crate::VOXEL_SIZE_M,
        )?;
        self.frames += 1;
        Ok(draws)
    }

    /// Replace the overlay drawn after 3D rendering. The list can be reused
    /// immediately. An empty list clears it, including on the next frame.
    pub fn set_overlay(&mut self, gpu: &mut Gpu, list: &Overlay) -> Result<()> {
        if self.hud.is_none() && !list.is_empty() {
            self.hud = Some(OverlayRenderer::new(gpu, HDR, 1)?);
        }
        if let Some(hud) = &mut self.hud { hud.prepare(gpu, 0, list)?; }
        Ok(())
    }

    /// Render one frame, wait for it, and return its per-pass GPU times.
    /// Frames accumulate exactly as in the viewer (temporal resolve,
    /// lighting cache), so a run of them converges to a still.
    pub fn render(&mut self, gpu: &Gpu, setup: &FrameSetup) -> Result<PassTimes> {
        // (what is laid over the tree from the eye is laid from the eye
        // the shaders have: `TraceRenderer::eye`)
        let eye = self.inner.eye(&setup.camera, &[]).to_array();
        self.prepare_actor_frame()?;
        let draws = self.draws(setup, eye)?;
        let (present, particles, frame) = (&self.present, &self.particles, self.frames);
        let body_count = self.bodies.upload_for_scene(&self.inner, eye, &self.body_list);
        let bodies = &self.bodies;
        let view = GasView::of(&setup.camera, eye, self.inner.width as f32 / self.inner.height as f32);
        let gas_parity = self.inner.next_parity();
        let gases = self.gas.prepare(gas_parity, &view, &self.gas_list);
        self.inner.set_gases(gases);
        let gas = &self.gas;
        let over = OverFrame { bodies, body_count, gas, particles, draws: &draws };
        let hud = self.hud.as_ref().filter(|h| h.has_draws(0));
        let detail = self.detail.as_ref().filter(|_| self.strength > 0.).map(|p| (p, self.strength));
        self.overlaid = over.any(gas_parity) || hud.is_some() || detail.is_some();
        let sheets = self.sheet.prepare(gas_parity, eye, &self.sheet_list, self.sheet_material);
        self.inner.set_sheets(sheets);
        let sheet = &self.sheet;
        let inner = &mut self.inner;
        let mut recorded: Result<usize> = Ok(0);
        check_wave(gpu,|d, cb,scene,vis,post| {
            gas.record_sends(d, cb, gas_parity);
            sheet.record_sends(d, cb, gas_parity);
            bodies.set_mode(gas_parity, if gpu.wave.is_some(){2}else{0});
            recorded = inner.record_paired(d, scene, setup, true, Some(bodies), Some((cb,post)), |parity, set| {
                particles.record_sim(d, cb, set, parity, frame, &draws);
                over.record_beside(d, cb, set, parity);
            });
            if let Ok(parity) = recorded {
                if cb!=post {
                    let extent=vk::Extent2D{width:inner.width,height:inner.height};
                    bodies.launch_view(d,vis,inner.frame_set(parity),parity,vk::Rect2D::default().extent(extent));
                }
                let cb=post;
                inner.timed_effects(d, cb, parity, true, |mark| {
                    let size = vk::Extent2D { width: inner.width, height: inner.height };
                    overlay(d, cb, inner.output().raw, size, present, &over, hud, detail, inner.frame_set(parity), parity, mark)
                });
            }
        })?;
        let parity = recorded?;
        self.bodies.mesh_frame_submitted(parity);
        Ok(self.inner.read_times(gpu, parity, true)?.unwrap_or_default())
    }

    /// Begin a particle effect once at `pos` (world metres): see
    /// [`ParticleRenderer::burst`].
    pub fn burst(&mut self, effect: usize, pos: [f64; 3], scale: f32) {
        self.particles.burst(effect, pos, scale);
    }

    /// See [`TraceRenderer::note_changed_box`].
    pub fn note_changed_box(&mut self, lo: [i64; 3], hi: [i64; 3]) {
        self.inner.note_changed_box(lo, hi);
    }

    /// Like [`render`](Self::render), first applying streamed world
    /// updates so the frame sees them - and taking with them where the
    /// trees' windows stand once they are in (`TraceRenderer::take_window`:
    /// this is where a packet is applied).
    pub fn render_streamed(
        &mut self,
        gpu: &Gpu,
        world: &mut crate::gpu_world::GpuWorld,
        packets: &[crate::stream::Packet],
        setup: &FrameSetup,
    ) -> Result<PassTimes> {
        self.inner.take_window(packets);
        let eye = self.inner.eye(&setup.camera, &[]).to_array();
        self.prepare_actor_frame()?;
        let draws = self.draws(setup, eye)?;
        let (present, particles, frame) = (&self.present, &self.particles, self.frames);
        let body_count = self.bodies.upload_for_scene(&self.inner, eye, &self.body_list);
        let bodies = &self.bodies;
        let view = GasView::of(&setup.camera, eye, self.inner.width as f32 / self.inner.height as f32);
        let gas_parity = self.inner.next_parity();
        let gases = self.gas.prepare(gas_parity, &view, &self.gas_list);
        self.inner.set_gases(gases);
        let gas = &self.gas;
        let over = OverFrame { bodies, body_count, gas, particles, draws: &draws };
        let hud = self.hud.as_ref().filter(|h| h.has_draws(0));
        let detail = self.detail.as_ref().filter(|_| self.strength > 0.).map(|p| (p, self.strength));
        self.overlaid = over.any(gas_parity) || hud.is_some() || detail.is_some();
        let sheets = self.sheet.prepare(gas_parity, eye, &self.sheet_list, self.sheet_material);
        self.inner.set_sheets(sheets);
        let sheet = &self.sheet;
        let inner = &mut self.inner;
        let mut recorded: Result<usize> = Ok(0);
        gpu.one_shot(|d, cb| {
            gas.record_sends(d, cb, gas_parity);
            sheet.record_sends(d, cb, gas_parity);
            recorded = world
                .record_packets(d, cb, 0, packets)
                .and_then(|()| {
                    inner.record_scene(d, cb, setup, true, Some(bodies), |parity, set| {
                        particles.record_sim(d, cb, set, parity, frame, &draws);
                        over.record_beside(d, cb, set, parity);
                    })
                });
            if let Ok(parity) = recorded {
                inner.timed_effects(d, cb, parity, true, |mark| {
                    let size = vk::Extent2D { width: inner.width, height: inner.height };
                    overlay(d, cb, inner.output().raw, size, present, &over, hud, detail, inner.frame_set(parity), parity, mark)
                });
            }
        })?;
        let parity = recorded?;
        self.bodies.mesh_frame_submitted(parity);
        Ok(self.inner.read_times(gpu, parity, true)?.unwrap_or_default())
    }

    /// See [`Renderer::take_trace_stats`].
    pub fn take_trace_stats(&mut self) -> [u32; 128] {
        self.inner.take_trace_stats()
    }

    /// Resolved camera-ray distances to the voxel world in metres, in
    /// row-major display order, before raster overlays. Sky is infinity.
    /// A synchronous diagnostic readback. For exact rays capture at full
    /// rate, since interleaved modes also contain reconstructed distances.
    pub fn read_world_depth(&mut self, gpu: &Gpu) -> Result<Vec<f32>> {
        let (w, h) = (self.inner.width, self.inner.height);
        let src = self.inner.world_depth().raw;
        let target = self.readback.raw;
        gpu.one_shot(|d, cb| unsafe {
            let range = vk::ImageSubresourceRange::default()
                .aspect_mask(vk::ImageAspectFlags::COLOR).level_count(1).layer_count(1);
            let transition = |from, to, src_stage, dst_stage, src_access, dst_access| {
                let barrier = [vk::ImageMemoryBarrier2::default()
                    .old_layout(from).new_layout(to)
                    .src_stage_mask(src_stage).dst_stage_mask(dst_stage)
                    .src_access_mask(src_access).dst_access_mask(dst_access)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(src).subresource_range(range)];
                d.cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().image_memory_barriers(&barrier));
            };
            use vk::{AccessFlags2 as Access, ImageLayout as Layout, PipelineStageFlags2 as Stage};
            transition(Layout::GENERAL, Layout::TRANSFER_SRC_OPTIMAL,
                Stage::ALL_COMMANDS, Stage::COPY, Access::MEMORY_WRITE, Access::TRANSFER_READ);
            let copy = [vk::BufferImageCopy::default()
                .image_subresource(vk::ImageSubresourceLayers::default()
                    .aspect_mask(vk::ImageAspectFlags::COLOR).layer_count(1))
                .image_extent(vk::Extent3D { width: w, height: h, depth: 1 })];
            d.cmd_copy_image_to_buffer(cb, src, Layout::TRANSFER_SRC_OPTIMAL, target, &copy);
            transition(Layout::TRANSFER_SRC_OPTIMAL, Layout::GENERAL, Stage::COPY, Stage::ALL_COMMANDS,
                Access::TRANSFER_READ, Access::MEMORY_READ | Access::MEMORY_WRITE);
        })?;
        let n = w as usize * h as usize;
        let data = self.readback.mapped_slice().context("depth readback not mapped")?;
        let depths: &[f32] = bytemuck::cast_slice(&data[..n * 4]);
        Ok(depths.iter().map(|&v| if v > 1e29 { f32::INFINITY } else { v * crate::VOXEL_SIZE_M }).collect())
    }

    /// The last rendered frame as rgba8.
    pub fn read_pixels(&mut self, gpu: &Gpu) -> Result<Vec<u8>> {
        self.read_colour(gpu, self.overlaid)
    }

    /// The resolved frame of the same submission, before display filtering
    /// and overlays. During a quarter-rate turn with display filtering enabled,
    /// colour samples carry a subpixel offset until the display pass. Use
    /// [`Self::read_pixels`] for the final centred image. Both reads can be
    /// made in either order.
    pub fn read_resolved_pixels(&mut self, gpu: &Gpu) -> Result<Vec<u8>> {
        self.read_colour(gpu, false)
    }

    fn read_colour(&mut self, gpu: &Gpu, composed: bool) -> Result<Vec<u8>> {
        let (w, h) = (self.inner.width, self.inner.height);
        let (src, layout) = if composed {
            (self.present.raw, vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
        } else {
            (self.inner.output().raw, vk::ImageLayout::GENERAL)
        };
        let readback = self.readback.raw;
        gpu.one_shot(|d, cb| unsafe {
            d.cmd_copy_image_to_buffer(
                cb,
                src,
                layout,
                readback,
                &[vk::BufferImageCopy {
                    buffer_offset: 0,
                    buffer_row_length: 0,
                    buffer_image_height: 0,
                    image_subresource: vk::ImageSubresourceLayers {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        mip_level: 0,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                    image_offset: vk::Offset3D::default(),
                    image_extent: vk::Extent3D {
                        width: w,
                        height: h,
                        depth: 1,
                    },
                }],
            );
        })?;
        let n = w as usize * h as usize;
        let raw = &self.readback.mapped_slice().context("readback not mapped")?[..n * 8];
        let halves: &[u16] = bytemuck::cast_slice(raw);
        let mut out = vec![0u8; n * 4];
        for (px, h4) in out.chunks_exact_mut(4).zip(halves.chunks_exact(4)) {
            for c in 0..3 {
                px[c] = (half_to_f32(h4[c]).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            }
            px[3] = 255;
        }
        Ok(out)
    }

    pub fn destroy(self, gpu: &mut Gpu) {
        if let Some(hud) = self.hud { hud.destroy(gpu); }
        if let Some(detail) = self.detail { detail.destroy(gpu); }
        self.particles.destroy(gpu);
        self.bodies.destroy(gpu);
        self.gas.destroy(gpu);
        self.sheet.destroy(gpu);
        self.inner.destroy(gpu);
        gpu.destroy_buffer(self.readback);
        gpu.destroy_image(self.present);
    }
}

fn half_to_f32(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let e = ((h >> 10) & 0x1f) as i32;
    let m = (h & 0x3ff) as f32;
    let v = match e {
        0 => m * 2f32.powi(-24),
        31 => {
            if m == 0.0 {
                f32::INFINITY
            } else {
                0.0 // NaN: treat as black rather than poisoning the image
            }
        }
        _ => (1.0 + m / 1024.0) * 2f32.powi(e - 15),
    };
    sign * v
}

pub fn save_png(path: &std::path::Path, width: u32, height: u32, rgba: &[u8]) -> Result<()> {
    let file = std::fs::File::create(path)?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header()?;
    writer.write_image_data(rgba)?;
    Ok(())
}

/// Decode a PNG to (width, height, rgba8).
pub fn load_png(path: &std::path::Path) -> Result<(u32, u32, Vec<u8>)> {
    let dec = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path)?));
    let mut reader = dec.read_info()?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf)?;
    anyhow::ensure!(
        info.color_type == png::ColorType::Rgba && info.bit_depth == png::BitDepth::Eight,
        "expected an rgba8 png"
    );
    buf.truncate(info.buffer_size());
    Ok((info.width, info.height, buf))
}
