//! Bodies: voxels that are not part of the world's tree. Each is a small
//! grid of its own (a *model*: a crate, a boulder), placed and turned
//! anywhere, any number of times - whatever moves in a scene.
//!
//! They are drawn onto the finished frame (`body.vert`, `body.frag`): the
//! rasteriser finds the pixels a body's box covers, and in each the eye's
//! ray is walked through the body's grid. So a body costs what it covers
//! of the screen, is exactly where it is in every frame, and needs
//! nothing of the tree's machinery. The renderer is told what to draw and
//! where; what the bodies are and how they move is not its business.
//!
//! What light reaches a body past the world is kept from frame to frame
//! (`bodylight.comp`), by the slot a body is given: worked out again for
//! those that have moved, and for the rest in turn.

mod bounds;
mod coverage;
mod formations;
mod mesh;
mod sun;
pub(crate) use mesh::MeshPrograms;
mod order;

use crate::gpu::{Buffer, Compiler, Gpu, Image};
use anyhow::{Context, Result};
use ash::vk;
use bytemuck::{Pod, Zeroable};
use gpu_allocator::MemoryLocation;

/// Most bodies drawn in a frame.
pub const MAX_BODIES: usize = 4096;
/// Most models: those given once (`set_models`), and after them those
/// made while the world runs (`set_dynamic`) - what breaks off it.
pub const MAX_MODELS: usize = 1024;
/// Voxels a model made at run time may have at most: 8 x 8 x 8.
pub const DYN_VOXELS: usize = 512;
/// Words of voxels (four to a word) all models may have between them.
const MODEL_WORDS: usize = 1 << 19;
const MODEL_HEAD: usize = 4 * MAX_MODELS;
/// Words of light kept for a body (body_common.glsl).
const LIGHT_WORDS: usize = 512;
/// Most bodies whose light is worked out in a frame (520 rays each).
const RELIGHT_MAX: usize = 24;
/// The most bodies that cast a shadow on the world (the nearest). A
/// shadow is drawn as the box it can lie in, from the body down the
/// sun's way to the ground, and every pixel of that box is asked: for a
/// piece in the air it is a long box. (Ninety-six of them, with ten
/// blasts' pieces about, were 0.2 ms of a frame; all 570, 0.4.)
const SHADOWS_MOST: u32 = 16;
/// A body lying still has its light looked at again this often, frames.
const RELIGHT_EVERY: u64 = 512;

fn model_volume(dims: [u32; 3]) -> Result<usize> {
    anyhow::ensure!(!dims.contains(&0), "empty body model {dims:?}");
    dims.into_iter().try_fold(1usize, |n, d| n.checked_mul(d as usize))
        .context("body model dimensions overflow")
}

/// Check a prospective model table without allocating or touching a GPU.
/// Each static model begins on a separate word boundary. Dynamic models
/// each reserve a fixed-size slot, including temporarily small shapes.
pub fn check_model_sizes(sizes: impl IntoIterator<Item = [u32; 3]>, dynamic: usize) -> Result<()> {
    anyhow::ensure!(dynamic <= MAX_MODELS, "too many dynamic body models");
    let mut free = MODEL_WORDS - dynamic * (DYN_VOXELS / 4);
    for (index, dims) in sizes.into_iter().enumerate() {
        anyhow::ensure!(index < MAX_MODELS - dynamic, "more than {MAX_MODELS} body models");
        free = free.checked_sub(model_volume(dims)?.div_ceil(4)).context("body models: too many voxels")?;
    }
    Ok(())
}

#[test]
fn model_capacity_checks_rounding_overflow_and_existing_dynamic_slots() {
    assert!(check_model_sizes([[u32::MAX; 3]], 0).is_err());
    assert!(check_model_sizes([[1, 0, 1]], 0).is_err());
    assert!(check_model_sizes([[1; 3]], MAX_MODELS).is_err());
    let last = (MODEL_WORDS * 4 - DYN_VOXELS) as u32;
    assert!(check_model_sizes([[last, 1, 1]], 1).is_ok());
    assert!(check_model_sizes([[last - 1, 1, 1], [1; 3]], 1).is_err());
    assert!(check_model_sizes([[last - 4, 1, 1], [1; 3]], 1).is_ok());
    assert!(check_model_sizes([[last, 1, 1]], 2).is_err());
}

/// One body to draw.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Default, Debug)]
pub struct BodyInstance {
    /// Its centre of mass, metres from the camera.
    pub pos: [f32; 3],
    /// Which model (as given to `set_models`).
    pub model: f32,
    /// How it is turned (quaternion x y z w).
    pub rot: [f32; 4],
    /// Its centre of mass, metres from its grid's corner.
    pub com: [f32; 3],
    /// Preferred lighting slot below [`MAX_BODIES`]. Keep it stable for
    /// cache reuse. Visible instances sharing a slot get separate storage
    /// during upload, with the nearest retaining its preference.
    pub slot: f32,
    /// A ball of its model that is not there: its middle and its radius,
    /// in the model's own voxels (radius 0: none).
    pub cut: [f32; 4],
    /// Nothing of its model lower than this (its own voxels) is there.
    pub below: f32,
    /// Moving flag, nearby liquid flag, and a renderer-owned sunlight candidate.
    pub spare: [f32; 3],
}

/// The model of a body that is the world's prefab `p` (see
/// [`BodyRenderer::set_prefabs`]): drawn from the one copy of it the
/// world's tree holds, whatever its size.
pub const PREFAB_BASE: u32 = 0x8000;

pub struct BodyRenderer {
    format: vk::Format,
    meshes: Option<mesh::MeshDraw>,
    crowd: Option<formations::CrowdDraw>,
    layout: vk::PipelineLayout,
    pipeline: LightingPipelines,
    frame_layout: vk::DescriptorSetLayout,
    set_layout: vk::DescriptorSetLayout,
    pool: vk::DescriptorPool,
    set: vk::DescriptorSet,
    models: Buffer,
    /// Camera-relative bounds for water rays, built from the same uploaded body instances.
    bounds: bounds::Bounds,
    bounds_buffer: Buffer,
    bounds_count: [u32; 2],
    bounds_root: [Option<([f32; 3], [f32; 3])>; 2],
    reflected_shade: LightingPipelines,
    trace_height: [u32; 2],
    point_lights: [bool; 2],
    sun_up: [bool; 2],
    /// The world's prefabs, for bodies that are one (body_common.glsl).
    prefabs: Buffer,
    /// This frame's bodies and last frame's (two frames may be in flight).
    insts: Buffer,
    depth: Image,
    model_count: usize,
    /// The word the run-time models' voxels begin at.
    dyn_base: usize,
    light_pipeline: vk::Pipeline,
    light: Buffer,
    /// Each frame's list of bodies to light (two may be in flight), and
    /// how many are on it.
    relight: Buffer,
    relit: [u32; 2],
    /// By slot: where its body was (and which) when its light was last
    /// worked out, and in which frame.
    lit: Vec<(u64, u64)>,
    order: order::DrawCache,
    queue: order::Relight,
    frame: u64,
}

/// Which body is where, turned how: the same for as long as it lies
/// still (to a millimetre: where it is from the camera changes with the
/// camera, and comes back to the same place in the world only so nearly).
fn where_key(cam: &[f64; 3], b: &BodyInstance) -> u64 {
    let mut h = b.model.to_bits() as u64;
    for a in 0..3 {
        let mm = ((cam[a] + b.pos[a] as f64) * 1000.0).round() as i64 as u64;
        h = h.rotate_left(21) ^ mm.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
    for w in b.rot {
        h = h.rotate_left(13) ^ w.to_bits() as u64;
    }
    h
}

const STAGES: vk::ShaderStageFlags = vk::ShaderStageFlags::ALL;

/// Lighting variants selected by boolean specialization constant 2.
/// Keep the local-light BVH walk out of sunlight-only scenes and the
/// detailed mesh probes out of distant crowd lighting.
#[derive(Default)]
struct LightingPipelines([vk::Pipeline; 2]);

impl LightingPipelines {
    fn new(
        device: &ash::Device,
        mut create: impl FnMut(&vk::SpecializationInfo, bool) -> Result<vk::Pipeline>,
    ) -> Result<Self> {
        let entries = [vk::SpecializationMapEntry::default().constant_id(2).size(4)];
        let mut variant = |flag: u32| {
            let data = flag.to_ne_bytes();
            create(&vk::SpecializationInfo::default().map_entries(&entries).data(&data), flag != 0)
        };
        let first = variant(0)?;
        match variant(1) {
            Ok(second) => Ok(Self([first, second])),
            Err(e) => {
                unsafe { device.destroy_pipeline(first, None); }
                Err(e)
            }
        }
    }

    fn get(&self, flag: bool) -> vk::Pipeline {
        self.0[usize::from(flag)]
    }

    fn destroy(self, device: &ash::Device) {
        for pipeline in self.0 {
            unsafe { device.destroy_pipeline(pipeline, None) }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Program { Voxels, MeshReceiver, Mesh, MeshEarly, MeshSun, Ground, Crowd { refined: bool, fade: bool }, CrowdCast, CrowdCompact, CrowdGather{refined:bool,fade:bool}, CrowdKeys, CrowdCluster, CrowdMask, CrowdWindow, Distant, Footprint(bool), LiveGround(bool), Resolve, ResolveCached }

impl BodyRenderer {
    fn compute(gpu: &Compiler, layout: vk::PipelineLayout, code: &[u8], spec: Option<&vk::SpecializationInfo>) -> Result<vk::Pipeline> {
        let d = &gpu.device;
        let module = gpu.create_shader_module(code)?;
        let mut stage = vk::PipelineShaderStageCreateInfo::default()
            .stage(vk::ShaderStageFlags::COMPUTE).module(module).name(c"main");
        if let Some(spec) = spec { stage = stage.specialization_info(spec); }
        let info = [vk::ComputePipelineCreateInfo::default().stage(stage).layout(layout)];
        unsafe {
            let pipelines = d.create_compute_pipelines(gpu.cache, &info, None);
            d.destroy_shader_module(module, None);
            Ok(pipelines.map_err(|(_, error)| error)?[0])
        }
    }

    fn draw_pipeline(gpu: &Compiler, layout: vk::PipelineLayout, format: vk::Format, depth_format: vk::Format, program: Program) -> Result<LightingPipelines> {
        LightingPipelines::new(&gpu.device, |spec, lamps| Self::surface(gpu, layout, format, depth_format, program, Some((spec, lamps))))
    }

    fn surface(gpu: &Compiler, layout: vk::PipelineLayout, format: vk::Format, depth_format: vk::Format,
        program: Program, spec: Option<(&vk::SpecializationInfo, bool)>) -> Result<vk::Pipeline> {
        Self::raster(gpu, layout, format, depth_format, program, spec, vk::SampleCountFlags::TYPE_1)
    }

    fn raster(gpu: &Compiler, layout: vk::PipelineLayout, format: vk::Format, depth_format: vk::Format,
        program: Program, spec: Option<(&vk::SpecializationInfo, bool)>, samples: vk::SampleCountFlags) -> Result<vk::Pipeline> {
        use crate::shaders;
        let d = &gpu.device;
        let depth_only = matches!(program,Program::MeshSun|Program::CrowdCast);
        let triangles = matches!(program, Program::Mesh | Program::MeshEarly | Program::MeshSun);
        let coarse = gpu.coarse_shading && matches!(program, Program::Voxels | Program::MeshReceiver);
        let voxel_vert = if coarse { shaders::BODY_VERT_COARSE } else { shaders::BODY_VERT };
        // A ray-query module costs fragment time even when specialization
        // removes its lamp loop. Sunlight uses the ordinary depth map.
        let queries = gpu.triangle_queries && spec.is_some_and(|(_, lamps)| lamps);
        let clusters = matches!(program,Program::CrowdCluster|Program::CrowdMask);
        let (vertex, fragment) = match program {
            Program::Mesh if queries => (shaders::MESH_VERT, shaders::MESH_QUERY_FRAG),
            Program::MeshEarly if queries => (shaders::MESH_VERT, shaders::MESH_QUERY_EARLY_FRAG),
            Program::MeshEarly => (shaders::MESH_VERT, shaders::MESH_EARLY_FRAG),
            Program::MeshReceiver if queries => (voxel_vert, shaders::BODY_QUERY_FRAG),
            Program::Mesh | Program::MeshSun => (shaders::MESH_VERT, shaders::MESH_FRAG),
            Program::CrowdMask=>(shaders::CROWD_MASK,shaders::CROWD_MASK_FRAG),
            Program::CrowdGather{refined:true,..}=>(shaders::CROWD_COMPACT,shaders::CROWD_RECEIVE),
            Program::CrowdGather{refined:false,fade}=>(shaders::CROWD_GATHER,if fade{shaders::CROWD_FRAG}else{shaders::CROWD_OPAQUE}),
            Program::CrowdCluster => (shaders::CROWD_CLUSTER,shaders::CROWD_CLUSTER_FRAG),
            Program::CrowdKeys => (shaders::CROWD_KEYS,shaders::CROWD_KEY_FRAG),
            Program::CrowdCompact => (shaders::CROWD_COMPACT,shaders::CROWD_OPAQUE_RECEIVE),
            Program::CrowdWindow => (shaders::CROWD_WINDOW, shaders::CROWD_OPAQUE),
            Program::CrowdCast => (shaders::CROWD_CAST, shaders::CROWD_FRAG),
            Program::Crowd { refined: true, fade } => (shaders::CROWD_REFINED,
                if fade { shaders::CROWD_RECEIVE } else { shaders::CROWD_OPAQUE_RECEIVE }),
            Program::Crowd { refined: false, fade } => (shaders::CROWD_VERT,
                if fade { shaders::CROWD_FRAG } else { shaders::CROWD_OPAQUE }),
            Program::ResolveCached => (shaders::CROWD_RESOLVE_VERT, shaders::CROWD_RESOLVE_CACHED),
            Program::Resolve => (shaders::CROWD_RESOLVE_VERT, shaders::CROWD_RESOLVE_FRAG),
            Program::LiveGround(under) => (shaders::CROWD_GROUND_VERT, if under { shaders::CROWD_LIVE_UNDER } else { shaders::CROWD_LIVE_GROUND }),
            Program::Distant if samples == coverage::SAMPLES => (shaders::CROWD_FAR_VERT, shaders::CROWD_FAR_COVERAGE),
            Program::Distant => (shaders::CROWD_FAR_VERT, shaders::CROWD_FAR_FRAG),
            Program::Footprint(under) => (shaders::CROWD_GROUND_VERT, if under { shaders::CROWD_UNDER } else { shaders::CROWD_GROUND_FRAG }),
            Program::Ground => (shaders::MESH_GROUND_VERT, shaders::MESH_GROUND_FRAG),
            Program::MeshReceiver => (voxel_vert, shaders::BODY_MESH_FRAG),
            Program::Voxels => (voxel_vert, shaders::BODY_FRAG),
        };
        gpu.surface_pipeline(vertex, fragment, |stages| unsafe {
            let mut stages = [stages[0], stages[1]];
            if clusters { stages[0]=stages[0].stage(vk::ShaderStageFlags::MESH_EXT); }
            if let Some((spec, _)) = spec { stages[1] = stages[1].specialization_info(spec); }
            let bindings = [vk::VertexInputBindingDescription::default()
                .stride(size_of::<crate::mesh::Vertex>() as u32).input_rate(vk::VertexInputRate::VERTEX)];
            let attributes = mesh::attributes();
            let crowd_binding = [vk::VertexInputBindingDescription::default()
                .stride(size_of::<crate::crowd::Vertex>() as u32).input_rate(vk::VertexInputRate::VERTEX)];
            let crowd_attributes = [
                vk::VertexInputAttributeDescription::default().format(vk::Format::R32G32B32_SFLOAT),
                vk::VertexInputAttributeDescription::default().location(1).format(vk::Format::R32_UINT).offset(12),
            ];
            let mut vertex_input = vk::PipelineVertexInputStateCreateInfo::default();
            if triangles {
                vertex_input = vertex_input.vertex_binding_descriptions(&bindings).vertex_attribute_descriptions(&attributes);
            } else if matches!(program,Program::Crowd { .. } | Program::CrowdWindow | Program::CrowdKeys | Program::CrowdCast) {
                vertex_input = vertex_input.vertex_binding_descriptions(&crowd_binding).vertex_attribute_descriptions(&crowd_attributes);
            }
            let topology = if matches!(program, Program::Distant | Program::Footprint(_) | Program::LiveGround(_)) {
                vk::PrimitiveTopology::TRIANGLE_STRIP
            } else { vk::PrimitiveTopology::TRIANGLE_LIST };
            let assembly = vk::PipelineInputAssemblyStateCreateInfo::default().topology(topology);
            let viewport = vk::PipelineViewportStateCreateInfo::default().viewport_count(1).scissor_count(1);
            let raster = vk::PipelineRasterizationStateCreateInfo::default()
                .polygon_mode(vk::PolygonMode::FILL)
                .cull_mode(if matches!(program, Program::Crowd { .. } | Program::CrowdWindow | Program::CrowdKeys | Program::CrowdCluster | Program::CrowdCompact | Program::CrowdGather{..} | Program::CrowdMask) {
                    vk::CullModeFlags::BACK
                } else if matches!(program, Program::CrowdCast) {
                    // The sun projection reverses winding relative to the camera.
                    vk::CullModeFlags::FRONT
                } else {
                    vk::CullModeFlags::NONE
                })
                .front_face(vk::FrontFace::COUNTER_CLOCKWISE)
                .line_width(1.0);
            let multisample =
                vk::PipelineMultisampleStateCreateInfo::default().rasterization_samples(samples);
            let depth_state = vk::PipelineDepthStencilStateCreateInfo::default()
                .depth_test_enable(true)
                .depth_write_enable(true)
                .depth_compare_op(if depth_only { vk::CompareOp::LESS } else { vk::CompareOp::GREATER });
            // Preserve frame alpha. Only the intermediate actor pass records coverage.
            let mut mask = vk::ColorComponentFlags::R | vk::ColorComponentFlags::G | vk::ColorComponentFlags::B;
            if samples != vk::SampleCountFlags::TYPE_1 {
                mask |= vk::ColorComponentFlags::A;
            }
            let blend_att = [vk::PipelineColorBlendAttachmentState::default()
                .color_write_mask(mask)
                .blend_enable(matches!(program,Program::Resolve|Program::ResolveCached))
                .src_color_blend_factor(vk::BlendFactor::ONE)
                .dst_color_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)];
            let colors = usize::from(!depth_only);
            let blend = vk::PipelineColorBlendStateCreateInfo::default().attachments(&blend_att[..colors]);
            let dynamic = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
            let dynamic_state = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic);
            let formats = [format];
            let mut rendering = vk::PipelineRenderingCreateInfo::default()
                .color_attachment_formats(&formats[..colors])
                .depth_attachment_format(depth_format);
            // (a fragment a pixel, unless the primitive says otherwise)
            let mut rate = vk::PipelineFragmentShadingRateStateCreateInfoKHR::default()
                .fragment_size(vk::Extent2D { width: 1, height: 1 })
                .combiner_ops([vk::FragmentShadingRateCombinerOpKHR::REPLACE, vk::FragmentShadingRateCombinerOpKHR::KEEP]);
            let mut info = vk::GraphicsPipelineCreateInfo::default()
                .stages(&stages[..1 + colors])
                .vertex_input_state(&vertex_input)
                .input_assembly_state(&assembly)
                .viewport_state(&viewport)
                .rasterization_state(&raster)
                .multisample_state(&multisample)
                .depth_stencil_state(&depth_state)
                .color_blend_state(&blend)
                .dynamic_state(&dynamic_state)
                .layout(layout)
                .push_next(&mut rendering);
            if clusters {
                info.p_vertex_input_state=std::ptr::null();
                info.p_input_assembly_state=std::ptr::null();
            }
            if coarse {
                info = info.push_next(&mut rate);
            }
            d.create_graphics_pipelines(gpu.cache, &[info], None)
        })
    }

    /// Change the swapchain colour format while the GPU is idle. Keep the frame and simulation data.
    pub fn set_surface_format(&mut self, gpu: &Gpu, format: vk::Format) -> Result<()> {
        let next = Self::draw_pipeline(&gpu.compiler(), self.layout, format, self.depth.format, Program::Voxels)?;
        if let Some(mesh) = &mut self.meshes {
            if let Err(error) = mesh.set_format(gpu, self.layout, format, self.depth.format) {
                next.destroy(&gpu.device);
                return Err(error);
            }
        }
        if let Some(draw) = &mut self.crowd {
            if let Err(error) = draw.set_format(gpu, self.layout, format, self.depth.format) {
                next.destroy(&gpu.device);
                return Err(error);
            }
        }
        std::mem::replace(&mut self.pipeline, next).destroy(&gpu.device);
        self.format = format;
        Ok(())
    }

    /// `frame_layout`: the layout of the trace renderer's descriptor sets;
    /// `format` and `extent`: of the images bodies will be drawn onto.
    pub fn new(
        gpu: &mut Gpu,
        frame_layout: vk::DescriptorSetLayout,
        format: vk::Format,
        extent: vk::Extent2D,
    ) -> Result<Self> {
        let models = gpu.create_buffer(
            "body-models",
            ((MODEL_HEAD + MODEL_WORDS) * 4) as u64,
            vk::BufferUsageFlags::STORAGE_BUFFER,
            MemoryLocation::CpuToGpu,
        )?;
        // (none, until `set_prefabs`: a block size and no prefab)
        let mut prefabs = gpu.create_buffer(
            "body-prefabs",
            64,
            vk::BufferUsageFlags::STORAGE_BUFFER,
            MemoryLocation::CpuToGpu,
        )?;
        if let Some(out) = prefabs.mapped_slice_mut() {
            out[..64].fill(0);
            out[..4].copy_from_slice(&16u32.to_ne_bytes());
        }
        let insts = gpu.create_buffer(
            "body-instances",
            (2 * MAX_BODIES * std::mem::size_of::<BodyInstance>()) as u64,
            vk::BufferUsageFlags::STORAGE_BUFFER,
            MemoryLocation::CpuToGpu,
        )?;
        let depth = gpu.create_depth_image("body-depth", extent.width.max(1), extent.height.max(1))?;
        let light = gpu.create_buffer(
            "body-light",
            (MAX_BODIES * LIGHT_WORDS * 4) as u64,
            vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_DST,
            MemoryLocation::GpuOnly,
        )?;
        let relight = gpu.create_buffer(
            "body-relight",
            (2 * RELIGHT_MAX * 4) as u64,
            vk::BufferUsageFlags::STORAGE_BUFFER,
            MemoryLocation::CpuToGpu,
        )?;
        let bounds_buffer = gpu.create_buffer(
            "body-reflection-bounds",
            (2 * bounds::CAPACITY * size_of::<bounds::Node>()) as u64,
            vk::BufferUsageFlags::STORAGE_BUFFER,
            MemoryLocation::CpuToGpu,
        )?;
        let raw_light = light.raw;
        gpu.one_shot(|d, cb| unsafe { d.cmd_fill_buffer(cb, raw_light, 0, vk::WHOLE_SIZE, 0) })?;
        unsafe {
            let d = &gpu.device;
            let bindings = [0u32, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11].map(|b| {
                vk::DescriptorSetLayoutBinding::default()
                    .binding(b)
                    .descriptor_type(if b == 7 || b == 11 { vk::DescriptorType::COMBINED_IMAGE_SAMPLER } else { vk::DescriptorType::STORAGE_BUFFER })
                    .descriptor_count(1)
                    .stage_flags(if b == 7 || b == 11 { vk::ShaderStageFlags::FRAGMENT } else { STAGES })
            });
            let set_layout = d.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings),
                None,
            )?;
            let pool = d.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default().max_sets(1).pool_sizes(&[vk::DescriptorPoolSize {
                    ty: vk::DescriptorType::STORAGE_BUFFER,
                    descriptor_count: 10,
                }, vk::DescriptorPoolSize {
                    ty: vk::DescriptorType::COMBINED_IMAGE_SAMPLER,
                    descriptor_count: 2,
                }]),
                None,
            )?;
            let set = d.allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default().descriptor_pool(pool).set_layouts(&[set_layout]),
            )?[0];
            let infos = [&models, &insts, &light, &relight, &prefabs, &bounds_buffer, &models]
                .map(|b| [vk::DescriptorBufferInfo::default().buffer(b.raw).offset(0).range(vk::WHOLE_SIZE)]);
            let writes: Vec<_> = infos
                .iter()
                .enumerate()
                .map(|(b, info)| {
                    vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(b as u32)
                        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                        .buffer_info(info)
                })
                .collect();
            d.update_descriptor_sets(&writes, &[]);

            let push = [vk::PushConstantRange::default().stage_flags(STAGES).size(128)];
            let layouts = [frame_layout, set_layout];
            let layout = d.create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default().set_layouts(&layouts).push_constant_ranges(&push),
                None,
            )?;
            let pipeline = Self::draw_pipeline(&gpu.compiler(), layout, format, depth.format, Program::Voxels)?;
            let light_pipeline = Self::compute(&gpu.compiler(), layout, crate::shaders::BODY_LIGHT, None)?;
            let reflected_shade = LightingPipelines::new(d, |spec, _| Self::compute(&gpu.compiler(), layout, crate::shaders::SHADE_BODIES, Some(spec)))?;
            Ok(Self {
                format,
                meshes: None,
                crowd: None,
                bounds: bounds::Bounds::default(),
                bounds_buffer,
                bounds_count: [0; 2],
                bounds_root: [None; 2],
                reflected_shade,
                trace_height: [u32::MAX; 2],
                point_lights: [true; 2],
                sun_up: [true; 2],
                layout,
                pipeline,
                frame_layout,
                set_layout,
                pool,
                set,
                models,
                prefabs,
                insts,
                depth,
                model_count: 0,
                dyn_base: MODEL_HEAD,
                light_pipeline,
                light,
                relight,
                relit: [0; 2],
                lit: vec![(u64::MAX, 0); MAX_BODIES],
                order: order::DrawCache::default(),
                queue: order::Relight::default(),
                frame: 0,
            })
        }
    }

    /// The models there are: for each, its size in voxels and a material
    /// for every voxel (0: none), `x + dx (y + dy z)`. Call with no frame
    /// in flight that draws bodies.
    /// The world's prefabs (`World::prefabs`), so that a body can be one
    /// of them - model [`PREFAB_BASE`] + its index. To be called while no
    /// frame is being drawn (it replaces a buffer the shaders read).
    pub fn set_prefabs(&mut self, gpu: &mut Gpu, table: &crate::world::PrefabTable) -> Result<()> {
        let count = table.dims.len();
        let blocks: usize = table.blocks.iter().map(|b| b.len()).sum();
        let words = 4 + 4 * count + 4 * blocks;
        let mut fresh = gpu.create_buffer(
            "body-prefabs",
            (words * 4) as u64,
            vk::BufferUsageFlags::STORAGE_BUFFER,
            MemoryLocation::CpuToGpu,
        )?;
        {
            let out = fresh.mapped_slice_mut().context("body prefabs not mapped")?;
            let mut put = |word: usize, v: u32| out[word * 4..word * 4 + 4].copy_from_slice(&v.to_ne_bytes());
            put(0, table.block as u32);
            put(1, count as u32);
            let mut at = 4 + 4 * count;
            for (p, (dims, recs)) in table.dims.iter().zip(&table.blocks).enumerate() {
                put(4 + 4 * p, at as u32);
                for a in 0..3 {
                    put(5 + 4 * p + a, dims[a]);
                }
                for rec in recs {
                    let n = rec.map(|r| r.node).unwrap_or(crate::world::GpuNode { mask: [0; 2], base: 0, meta: 0 });
                    put(at, n.mask[0]);
                    put(at + 1, n.mask[1]);
                    put(at + 2, n.base);
                    put(at + 3, n.meta);
                    at += 4;
                }
            }
        }
        let info = [vk::DescriptorBufferInfo::default().buffer(fresh.raw).offset(0).range(vk::WHOLE_SIZE)];
        unsafe {
            gpu.device.device_wait_idle()?;
            gpu.device.update_descriptor_sets(
                &[vk::WriteDescriptorSet::default()
                    .dst_set(self.set)
                    .dst_binding(4)
                    .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                    .buffer_info(&info)],
                &[],
            );
        }
        self.order.invalidate();
        self.lit.fill((u64::MAX, 0));
        self.bounds.prefabs = table.dims.iter()
            .map(|dims| dims.map(|v| v * table.block as u32)).collect();
        gpu.destroy_buffer(std::mem::replace(&mut self.prefabs, fresh));
        Ok(())
    }

    /// Replace the two model tables as a unit while the queue is idle.
    /// No existing model is lost if the new prefab buffer cannot be allocated.
    pub fn set_world_models(&mut self, gpu: &mut Gpu, table: Option<&crate::world::PrefabTable>, models: &[([u32; 3], &[u8])]) -> Result<()> {
        self.validate_models(models)?;
        if let Some(table) = table {
            self.set_prefabs(gpu, table)?;
        } else if !self.bounds.prefabs.is_empty() {
            self.set_prefabs(gpu, &crate::world::PrefabTable {
                block: 1, dims: Vec::new(), blocks: Vec::new(), nodes: 0..0, mats: 0..0,
            })?;
        }
        self.write_models(models);
        Ok(())
    }

    pub fn set_models(&mut self, models: &[([u32; 3], &[u8])]) -> Result<()> {
        self.validate_models(models)?;
        self.write_models(models);
        Ok(())
    }

    fn validate_models(&self, models: &[([u32; 3], &[u8])]) -> Result<()> {
        // Reject the whole table before touching a currently drawn model.
        check_model_sizes(models.iter().map(|m| m.0), 0)?;
        for (i, (dims, mats)) in models.iter().enumerate() {
            anyhow::ensure!(mats.len() == model_volume(*dims)?, "body model {i}: {} voxels for {dims:?}", mats.len());
        }
        self.models.mapped_slice().context("body models not mapped")?;
        Ok(())
    }

    fn write_models(&mut self, models: &[([u32; 3], &[u8])]) {
        let out = self.models.mapped_slice_mut().expect("validated model mapping");
        let mut word = MODEL_HEAD;
        for (i, (dims, mats)) in models.iter().enumerate() {
            let head = [word as u32, dims[0], dims[1], dims[2]];
            out[i * 16..i * 16 + 16].copy_from_slice(bytemuck::cast_slice(&head));
            out[word * 4..word * 4 + mats.len()].copy_from_slice(mats);
            word += mats.len().div_ceil(4);
        }
        // An unchanged pose and slot may now name different geometry.
        self.lit.fill((u64::MAX, 0));
        self.order.invalidate();
        self.bounds.models = models.iter().map(|(dims, _)| *dims).collect();
        self.model_count = models.len();
        self.dyn_base = word;
    }

    /// How many models can be made at run time, beside those given.
    pub fn dynamic_slots(&self) -> usize {
        (MAX_MODELS - self.model_count).min((MODEL_HEAD + MODEL_WORDS - self.dyn_base) / (DYN_VOXELS / 4))
    }

    /// Make the run-time model `slot` (of [`Self::dynamic_slots`]) this
    /// grid of voxels - at most [`DYN_VOXELS`] of them. Returns the index
    /// bodies are to name it by. (A body still drawn from the slot's old
    /// model is drawn from the new one at once: take such bodies out
    /// first.)
    pub fn set_dynamic(&mut self, slot: usize, dims: [u32; 3], mats: &[u8]) -> Result<u32> {
        let n = model_volume(dims)?;
        anyhow::ensure!(slot < self.dynamic_slots(), "no run-time body model {slot}");
        anyhow::ensure!(n == mats.len() && n <= DYN_VOXELS, "a run-time body model of {dims:?}");
        let index = self.model_count + slot;
        let word = self.dyn_base + slot * (DYN_VOXELS / 4);
        let out = self.models.mapped_slice_mut().context("body models not mapped")?;
        out[word * 4..word * 4 + n].copy_from_slice(mats);
        let head = [word as u32, dims[0], dims[1], dims[2]];
        out[index * 16..index * 16 + 16].copy_from_slice(bytemuck::cast_slice(&head));
        if self.bounds.models.len() <= index {
            self.bounds.models.resize(index + 1, [0; 3]);
        }
        self.order.invalidate();
        self.bounds.models[index] = dims;
        Ok(index as u32)
    }

    /// The bodies of the frame of `parity`, seen from `cam` (metres): how
    /// many of them will be drawn (give it to `record`).
    pub fn upload(&mut self, parity: usize, cam: [f64; 3], bodies: &[BodyInstance]) -> u32 {
        self.upload_with_sun(parity, cam, bodies, None)
    }

    /// Use the same light set as the frame that will shade these instances.
    pub fn upload_for_scene(
        &mut self,
        renderer: &crate::renderer::TraceRenderer,
        cam: [f64; 3],
        bodies: &[BodyInstance],
    ) -> u32 {
        let parity = renderer.next_parity();
        let count = self.upload_with_sun(parity, cam, bodies, Some(renderer.environment().sun_dir));
        self.trace_height[parity] = renderer.height;
        self.point_lights[parity] = renderer.has_point_lights();
        count
    }

    /// Upload the frame's bodies using the renderer's sun direction to reject
    /// bodies that cannot shadow one another. With no direction the shaders
    /// query the full hierarchy using the actual frame uniform.
    pub fn upload_with_sun(
        &mut self,
        parity: usize,
        cam: [f64; 3],
        bodies: &[BodyInstance],
        sun: Option<glam::Vec3>,
    ) -> u32 {
        self.trace_height[parity] = u32::MAX;
        self.point_lights[parity] = true; // Unspecified lights use the general pipeline.
        self.sun_up[parity] = sun.is_none_or(|direction| direction.y > 0.02);
        // Nearest first (and, of more than there is room for, the
        // nearest): a body behind one drawn already has its pixels given
        // up before they are worked out (body.vert).
        let upload = self.order.update(bodies, &mut self.bounds, sun, parity);
        let bodies = self.order.instances();
        let count = bodies.len();
        if upload {
            let nodes = self.bounds.nodes();
            self.bounds_count[parity] = nodes.len() as u32;
            self.bounds_root[parity] = nodes.first().map(|n| (n.lo, n.hi));
            if !nodes.is_empty() {
                let start = parity * bounds::CAPACITY * size_of::<bounds::Node>();
                let bytes = bytemuck::cast_slice(nodes);
                self.bounds_buffer.mapped_slice_mut().unwrap()[start..start + bytes.len()].copy_from_slice(bytes);
            }
            if count > 0 {
                let Some(out) = self.insts.mapped_slice_mut() else {
                    self.order.invalidate();
                    return 0;
                };
                let start = parity * MAX_BODIES * size_of::<BodyInstance>();
                let bytes = bytemuck::cast_slice(bodies);
                out[start..start + bytes.len()].copy_from_slice(bytes);
            }
        }

        self.frame += 1;
        let frame = self.frame;
        let list = self.queue.choose(bodies, &cam, &self.lit, frame);
        if let Some(out) = self.relight.mapped_slice_mut() {
            for (k, (_, i)) in list.iter().enumerate() {
                let at = (parity * RELIGHT_MAX + k) * 4;
                out[at..at + 4].copy_from_slice(&i.to_ne_bytes());
                let b = &bodies[*i as usize];
                let key = where_key(&cam, b);
                self.lit[b.slot as usize] = (key, frame);
            }
            self.relit[parity] = list.len() as u32;
        } else {
            self.relit[parity] = 0;
        }
        count as u32
    }

    pub(crate) fn reaches_lamps(&self, parity: usize, camera: glam::DVec3, lights: &crate::local_light::LightTree) -> bool {
        let mesh = self.meshes.as_ref().and_then(|mesh| mesh.rays.bounds(parity));
        [self.bounds_root[parity], mesh].into_iter().flatten().any(|(lo, hi)| {
            let world = |p: [f32; 3]| (camera + glam::Vec3::from(p).as_dvec3()).to_array();
            lights.reaches(world(lo), world(hi))
        })
    }

    pub(crate) fn has_bounds(&self, parity: usize) -> bool {
        self.bounds_count[parity] != 0
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn shade_reflections(
        &self, d: &ash::Device, cb: vk::CommandBuffer, frame: vk::DescriptorSet,
        parity: usize, extent: [u32; 2], hole_base: u32, holes: vk::Buffer, mesh_rays: bool,
    ) {
        let rays = self.meshes.as_ref().filter(|_| mesh_rays).map(|mesh| &mesh.rays);
        let [mesh_base, mesh_count] = rays.map_or([0; 2], |r| r.params(parity));
        let params = |base, list| [
            base, list, (parity * bounds::CAPACITY) as u32, self.bounds_count[parity],
            (parity * MAX_BODIES) as u32, mesh_base, mesh_count,
        ];
        unsafe {
            d.cmd_bind_descriptor_sets(cb, vk::PipelineBindPoint::COMPUTE, self.layout, 0, &[frame, self.set], &[]);
            let pipeline = if let Some(rays) = rays {
                rays.record(d, cb, self.layout, parity);
                &rays.programs.shade
            } else { &self.reflected_shade };
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, pipeline.get(self.point_lights[parity]));
            d.cmd_push_constants(cb, self.layout, STAGES, 0, bytemuck::cast_slice(&params(0, 0)));
            d.cmd_dispatch(cb, extent[0].div_ceil(16), extent[1].div_ceil(8), 1);
            d.cmd_push_constants(cb, self.layout, STAGES, 0, bytemuck::cast_slice(&params(hole_base, 1)));
            d.cmd_dispatch_indirect(cb, holes, 16);
        }
    }

    pub(crate) fn record_lighting(
        &self, d: &ash::Device, cb: vk::CommandBuffer, frame_set: vk::DescriptorSet, parity: usize,
    ) {
        if self.relit[parity] == 0 || std::env::var_os("LV_NO_BODY_LIGHT").is_some() {
            return;
        }
        // Slots persist between frames. The previous frame's body and water
        // shaders can both have read a slot that is about to be refreshed.
        let light = [vk::BufferMemoryBarrier2::default()
            .buffer(self.light.raw)
            .size(vk::WHOLE_SIZE)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER | vk::PipelineStageFlags2::VERTEX_SHADER
                | vk::PipelineStageFlags2::FRAGMENT_SHADER)
            .src_access_mask(vk::AccessFlags2::SHADER_STORAGE_WRITE | vk::AccessFlags2::SHADER_STORAGE_READ)
            .dst_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
            .dst_access_mask(vk::AccessFlags2::SHADER_STORAGE_WRITE | vk::AccessFlags2::SHADER_STORAGE_READ)];
        unsafe {
            d.cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().buffer_memory_barriers(&light));
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.light_pipeline);
            d.cmd_bind_descriptor_sets(cb, vk::PipelineBindPoint::COMPUTE, self.layout,
                0, &[frame_set, self.set], &[]);
            let pass = [(parity * RELIGHT_MAX) as u32, 0, 0, 0, 0, 0];
            d.cmd_push_constants(cb, self.layout, STAGES, 0, bytemuck::cast_slice(&pass));
            d.cmd_dispatch(cb, self.relit[parity] * 8, 1, 1);
        }
    }

    /// Replace the window-sized depth attachment, with the device idle.
    pub fn resize_depth(&mut self, gpu: &mut Gpu, extent: vk::Extent2D) -> Result<()> {
        // Every pass uses the active render area and integer texel fetches.
        // Preserve the current allocation across tiling and maximize events.
        if extent.width <= self.depth.width && extent.height <= self.depth.height {
            return Ok(());
        }
        let next = gpu.create_depth_image("body-depth", extent.width, extent.height)?;
        if let Some(layer) = self.crowd.as_mut().and_then(|c| c.layer.as_mut()) {
            if let Err(e) = layer.resize(gpu, extent) {
                gpu.destroy_image(next);
                return Err(e);
            }
        }
        gpu.destroy_image(std::mem::replace(&mut self.depth, next));
        Ok(())
    }

    /// The sampled depth of the bodies drawn for each pixel of the window.
    pub fn depth_view(&self) -> vk::ImageView {
        self.depth.view
    }

    /// Put the bodies' depths in the layout they are read in
    /// (DEPTH_STENCIL_READ_ONLY_OPTIMAL). `drawn`: what `record` returned
    /// for the frame - if nothing was drawn there is nothing in them, and
    /// whoever reads them is to be told so.
    pub fn depth_to_read(&self, d: &ash::Device, cb: vk::CommandBuffer, drawn: bool) {
        let img = [vk::ImageMemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::EARLY_FRAGMENT_TESTS | vk::PipelineStageFlags2::LATE_FRAGMENT_TESTS
                | vk::PipelineStageFlags2::FRAGMENT_SHADER)
            .src_access_mask(vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE | vk::AccessFlags2::SHADER_READ)
            .dst_stage_mask(vk::PipelineStageFlags2::FRAGMENT_SHADER)
            .dst_access_mask(vk::AccessFlags2::SHADER_READ)
            .old_layout(if drawn { vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL } else { vk::ImageLayout::UNDEFINED })
            .new_layout(vk::ImageLayout::DEPTH_STENCIL_READ_ONLY_OPTIMAL)
            .image(self.depth.raw)
            .subresource_range(vk::ImageSubresourceRange {
                aspect_mask: vk::ImageAspectFlags::DEPTH,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: 1,
            })];
        unsafe { d.cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().image_memory_barriers(&img)) };
    }

    /// Draw the `count` bodies `upload` was given for this frame onto
    /// `target`, which is in the layout COLOR_ATTACHMENT_OPTIMAL and
    /// shows the frame whose depths `frame_set` (the trace renderer's set
    /// for the frame of `parity`) holds, on the part `area` of it. Before
    /// the frame's gases and particles. Returns whether anything was
    /// drawn (and so whether there is anything in `depth_view`).
    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        frame_set: vk::DescriptorSet,
        parity: usize,
        target: vk::ImageView,
        area: vk::Rect2D,
        count: u32,
    ) -> bool {
        if count == 0 && !self.has_meshes(parity) && !self.has_crowd(parity) {
            return false;
        }
        self.record_formation_light(d, cb, frame_set, parity, None);
        if count != 0 {
            self.record_lighting(d, cb, frame_set, parity);
        }
        // Standalone callers skip the terrain shade pass that normally
        // prepares the skinned triangles for the fragment shaders.
        if self.point_lights[parity] && self.has_meshes(parity) {
            let rays = &self.meshes.as_ref().unwrap().rays;
            unsafe {
                d.cmd_bind_descriptor_sets(cb, vk::PipelineBindPoint::COMPUTE, self.layout, 0, &[frame_set, self.set], &[]);
            }
            rays.record(d, cb, self.layout, parity);
        }
        self.record_lit(d, cb, frame_set, parity, target, area, count, true)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn launch_view(&self,d:&ash::Device,cb:vk::CommandBuffer,set:vk::DescriptorSet,parity:usize,area:vk::Rect2D) {
        let Some(draw)=self.crowd.as_ref().filter(|c|c.visible(parity)) else{return;};
        let n=std::env::var("LV_WAVE").ok().and_then(|n|n.parse::<u8>().ok()).unwrap_or_default();
        if n==0{return;}
        unsafe{
            d.cmd_bind_descriptor_sets(cb,vk::PipelineBindPoint::GRAPHICS,self.layout,0,&[set,self.set],&[]);
            draw.mark(cb,parity,0);
            draw.cast(d,cb,self.layout,parity,self.sun_up[parity]);
            draw.mark(cb,parity,1);
            draw.staged[parity].store(1,std::sync::atomic::Ordering::Relaxed);
            if n>=2 {
                if let Some(layer)=&draw.layer {
                    let pass=[area.extent.width as f32,area.extent.height as f32,area.offset.x as f32,area.offset.y as f32];
                    if draw.can_stage(parity){
                        draw.mark(cb,parity,2);
                        layer.begin(d,cb,area);
                        draw.begin_selection(d,cb,self.layout,set,parity,pass);
                    }
                }
            }
        }
    }
    pub(crate) fn record_lit(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        frame_set: vk::DescriptorSet,
        parity: usize,
        target: vk::ImageView,
        area: vk::Rect2D,
        count: u32,
        keep_depth: bool,
    ) -> bool {
        let fits = area.offset.x as u32 + area.extent.width <= self.depth.width
            && area.offset.y as u32 + area.extent.height <= self.depth.height;
        if (count == 0 && !self.has_meshes(parity) && !self.has_crowd(parity)) || !fits {
            return false;
        }
        self.record_formation_light(d, cb, frame_set, parity, Some(area.extent));
        let first = parity * MAX_BODIES;
        unsafe {
            let mem = [vk::MemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                .src_access_mask(vk::AccessFlags2::SHADER_WRITE)
                .dst_stage_mask(vk::PipelineStageFlags2::VERTEX_SHADER | vk::PipelineStageFlags2::FRAGMENT_SHADER)
                .dst_access_mask(vk::AccessFlags2::SHADER_READ | vk::AccessFlags2::UNIFORM_READ)];
            let depth_range = vk::ImageSubresourceRange {
                aspect_mask: vk::ImageAspectFlags::DEPTH,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: 1,
            };
            // (after whatever read the last frame's - the gases)
            let img = [vk::ImageMemoryBarrier2::default()
                .src_stage_mask(
                    vk::PipelineStageFlags2::EARLY_FRAGMENT_TESTS
                        | vk::PipelineStageFlags2::LATE_FRAGMENT_TESTS
                        | vk::PipelineStageFlags2::FRAGMENT_SHADER,
                )
                .src_access_mask(vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE | vk::AccessFlags2::SHADER_READ)
                .dst_stage_mask(vk::PipelineStageFlags2::EARLY_FRAGMENT_TESTS | vk::PipelineStageFlags2::LATE_FRAGMENT_TESTS)
                .dst_access_mask(
                    vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_READ | vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE,
                )
                .old_layout(vk::ImageLayout::UNDEFINED)
                .new_layout(vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL)
                .image(self.depth.raw)
                .subresource_range(depth_range)];
            d.cmd_pipeline_barrier2(
                cb,
                &vk::DependencyInfo::default().memory_barriers(&mem).image_memory_barriers(&img),
            );
            let colors = [vk::RenderingAttachmentInfo::default()
                .image_view(target)
                .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .load_op(vk::AttachmentLoadOp::LOAD)
                .store_op(vk::AttachmentStoreOp::STORE)];
            let depth = vk::RenderingAttachmentInfo::default()
                .image_view(self.depth.view)
                .image_layout(vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL)
                .load_op(vk::AttachmentLoadOp::CLEAR)
                // (kept: the gases are laid over the frame as far as a
                // body, where one is nearer than what the frame shows)
                .store_op(if keep_depth { vk::AttachmentStoreOp::STORE } else { vk::AttachmentStoreOp::DONT_CARE })
                .clear_value(vk::ClearValue { depth_stencil: vk::ClearDepthStencilValue { depth: 0.0, stencil: 0 } });
            d.cmd_bind_descriptor_sets(cb, vk::PipelineBindPoint::GRAPHICS, self.layout, 0, &[frame_set, self.set], &[]);
            let crowd = self.crowd.as_ref().filter(|c| c.visible(parity));
            if let Some(crowd) = crowd.filter(|c|c.staged[parity].load(std::sync::atomic::Ordering::Relaxed)==0) {
                crowd.mark(cb,parity,0);
                crowd.cast(d,cb,self.layout,parity,self.sun_up[parity]);
                crowd.mark(cb,parity,1);
                d.cmd_bind_descriptor_sets(cb, vk::PipelineBindPoint::GRAPHICS, self.layout, 1, &[self.set], &[]);
            }
            let mesh = self.meshes.as_ref().filter(|_| self.has_meshes(parity));
            if let Some(draw) = mesh {
                draw.cast(d, cb, self.layout, parity, self.sun_up[parity]);
            }
            let pass = [
                area.extent.width as f32,
                area.extent.height as f32,
                area.offset.x as f32,
                area.offset.y as f32,
            ];
            if let Some(draw) = crowd {
                if let Some(layer) = &draw.layer {
                    if draw.staged[parity].load(std::sync::atomic::Ordering::Relaxed)<3 {layer.begin(d, cb, area);}
                    draw.record(d, cb, self, parity, pass, true,frame_set);
                    layer.finish(d, cb);
                    if draw.cache_depth(parity) { layer.prepare_depth(d,cb,pass); }
                }
            }
            d.cmd_begin_rendering(
                cb,
                &vk::RenderingInfo::default()
                    .render_area(area)
                    .layer_count(1)
                    .color_attachments(&colors)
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
                    min_depth: 0.0,
                    max_depth: 1.0,
                }],
            );
            d.cmd_set_scissor(cb, 0, &[area]);
            if let Some(draw) = crowd {
                draw.record(d, cb, self, parity, pass, false,frame_set);
                d.cmd_bind_descriptor_sets(cb, vk::PipelineBindPoint::GRAPHICS, self.layout, 0, &[frame_set, self.set], &[]);
            }
            if let Some(draw) = mesh {
                draw.ground(d, cb, self.layout, parity, pass, self.sun_up[parity]);
            }
            if count > 0 {
                let mut pipeline = self.pipeline.get(self.point_lights[parity]);
                if let Some(draw) = mesh {
                    if let Some((receiver, volume)) = draw.receiver(parity, self.point_lights[parity], self.sun_up[parity]) {
                        pipeline = receiver;
                        d.cmd_push_constants(cb, self.layout, STAGES, 32, bytemuck::bytes_of(&volume));
                        d.cmd_push_constants(cb, self.layout, STAGES, 48, bytemuck::bytes_of(&draw.rays.params(parity)));
                    }
                }
                d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::GRAPHICS, pipeline);
            }
            // their shadows on the world, then the bodies (body.frag)
            for mode in [1u32, 0] {
                if count == 0 { break; }
                if std::env::var_os(if mode == 1 { "LV_NO_BODY_SHADOWS" } else { "LV_NO_BODY_DRAW" }).is_some() {
                    continue; // (diagnostic)
                }
                let mut push = [0u8; 32];
                push[..16].copy_from_slice(bytemuck::cast_slice(&pass));
                let tree = [mode, (parity * bounds::CAPACITY) as u32, self.bounds_count[parity], first as u32];
                push[16..].copy_from_slice(bytemuck::cast_slice(&tree));
                d.cmd_push_constants(cb, self.layout, STAGES, 0, &push);
                // (Shadows on the world of the nearest only - the list
                // is nearest first: with five hundred pieces of ten
                // blasts about, every one's shadow box was drawn, most
                // of them a few pixels of shade under a piece a few
                // pixels wide.)
                let of = if mode == 1 { count.min(SHADOWS_MOST) } else { count };
                d.cmd_draw(cb, 36, of, 0, first as u32);
            }
            if let Some(draw) = mesh {
                draw.record(d, cb, self, parity, pass, keep_depth);
            }
            d.cmd_end_rendering(cb);
        }
        true
    }

    pub fn destroy(self, gpu: &mut Gpu) {
        if let Some(meshes) = self.meshes { meshes.destroy(gpu); }
        gpu.mesh_programs.release(&gpu.device, self.layout);
        if let Some(crowd) = self.crowd { crowd.destroy(gpu); }
        unsafe {
            self.pipeline.destroy(&gpu.device);
            gpu.device.destroy_pipeline(self.light_pipeline, None);
            self.reflected_shade.destroy(&gpu.device);
            gpu.device.destroy_pipeline_layout(self.layout, None);
            gpu.device.destroy_descriptor_pool(self.pool, None);
            gpu.device.destroy_descriptor_set_layout(self.set_layout, None);
        }
        gpu.destroy_buffer(self.bounds_buffer);
        gpu.destroy_buffer(self.models);
        gpu.destroy_buffer(self.prefabs);
        gpu.destroy_buffer(self.insts);
        gpu.destroy_buffer(self.light);
        gpu.destroy_buffer(self.relight);
        gpu.destroy_image(self.depth);
    }
}
