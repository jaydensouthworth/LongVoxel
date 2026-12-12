//! Vulkan device bootstrap + small resource helpers (ash 0.38).

use anyhow::{Context as _, Result};
use ash::vk;
use gpu_allocator::vulkan::{
    Allocation, AllocationCreateDesc, AllocationScheme, Allocator, AllocatorCreateDesc,
};
use gpu_allocator::MemoryLocation;
use std::ffi::CStr;
use std::mem::ManuallyDrop;
mod pipeline_cache;

pub struct Gpu {
    /// The device says how much memory it has left (VK_EXT_memory_budget).
    has_budget: bool,
    /// True when this instance explicitly enabled the Vulkan validation layer.
    pub validation_enabled: bool,
    /// A primitive can say how coarsely its fragments are to be shaded
    /// (VK_KHR_fragment_shading_rate, by pipeline and by primitive, with
    /// a fragment shader that writes its own depth): see `bodies.rs`.
    pub coarse_shading: bool,
    /// Optional inline triangle queries. Voxel traversal uses the same
    /// compute shaders on every adapter.
    pub(crate) triangle_queries: Option<ash::khr::acceleration_structure::Device>,
    pub entry: ash::Entry,
    pub instance: ash::Instance,
    pub pdev: vk::PhysicalDevice,
    pub device: ash::Device,
    pub queue: vk::Queue,
    pub qfi: u32,
    pub props: vk::PhysicalDeviceProperties,
    pub cmd_pool: vk::CommandPool,
    pipelines: pipeline_cache::Cache,
    pub(crate) mesh_programs: crate::bodies::MeshPrograms,
    allocator: ManuallyDrop<Allocator>,
}

impl Gpu {
    /// Create an instance + device suitable for compute-based rendering.
    /// `need_surface_ext` enables swapchain-related extensions for windowed use.
    pub fn new(need_surface_ext: bool) -> Result<Self> {
        unsafe {
            let entry = ash::Entry::load().context("loading libvulkan")?;

            let app_name = CStr::from_bytes_with_nul(b"LongVoxel\0")?;
            let app_info = vk::ApplicationInfo::default()
                .application_name(app_name)
                .api_version(vk::API_VERSION_1_3);

            let validate = std::env::var("LONGVOXEL_VALIDATE").is_ok_and(|v| v == "1");
            let mut layers: Vec<*const i8> = Vec::new();
            let validation_layer =
                CStr::from_bytes_with_nul(b"VK_LAYER_KHRONOS_validation\0")?;
            if validate {
                let available = entry.enumerate_instance_layer_properties()?;
                if available.iter().any(|l| {
                    CStr::from_ptr(l.layer_name.as_ptr()) == validation_layer
                }) {
                    layers.push(validation_layer.as_ptr());
                    log::info!("validation layers enabled");
                } else {
                    log::warn!("LONGVOXEL_VALIDATE=1 but validation layer not found");
                }
            }

            let mut inst_exts: Vec<*const i8> = Vec::new();
            if need_surface_ext {
                // request only what the loader actually offers (e.g. pure-
                // Wayland systems may lack xcb)
                let avail = entry.enumerate_instance_extension_properties(None)?;
                let has = |name: &std::ffi::CStr| {
                    avail
                        .iter()
                        .any(|p| p.extension_name_as_c_str() == Ok(name))
                };
                for name in [
                    ash::khr::surface::NAME,
                    ash::khr::wayland_surface::NAME,
                    ash::khr::xcb_surface::NAME,
                    ash::khr::xlib_surface::NAME,
                ] {
                    if has(name) {
                        inst_exts.push(name.as_ptr());
                    }
                }
            }

            let instance = entry.create_instance(
                &vk::InstanceCreateInfo::default()
                    .application_info(&app_info)
                    .enabled_layer_names(&layers)
                    .enabled_extension_names(&inst_exts),
                None,
            )?;

            // Pick the most capable GPU: prefer discrete.
            let pdevs = instance.enumerate_physical_devices()?;
            anyhow::ensure!(!pdevs.is_empty(), "no Vulkan devices found");
            let pdev = *pdevs
                .iter()
                .max_by_key(|&&pd| {
                    let p = instance.get_physical_device_properties(pd);
                    match p.device_type {
                        vk::PhysicalDeviceType::DISCRETE_GPU => 3,
                        vk::PhysicalDeviceType::INTEGRATED_GPU => 2,
                        vk::PhysicalDeviceType::VIRTUAL_GPU => 1,
                        _ => 0,
                    }
                })
                .unwrap();
            let props = instance.get_physical_device_properties(pdev);
            log::info!(
                "using GPU: {}",
                CStr::from_ptr(props.device_name.as_ptr()).to_string_lossy()
            );

            // Queue family with graphics+compute (graphics implies transfer).
            let qfams = instance.get_physical_device_queue_family_properties(pdev);
            let qfi = qfams
                .iter()
                .position(|q| {
                    q.queue_flags
                        .contains(vk::QueueFlags::GRAPHICS | vk::QueueFlags::COMPUTE)
                })
                .context("no graphics+compute queue family")? as u32;

            let mut dev_exts: Vec<*const i8> = Vec::new();
            if need_surface_ext {
                dev_exts.push(ash::khr::swapchain::NAME.as_ptr());
            }
            let available = instance.enumerate_device_extension_properties(pdev)?;
            let supports = |name: &CStr| available.iter().any(|e| e.extension_name_as_c_str() == Ok(name));
            let has_budget = supports(ash::ext::memory_budget::NAME);
            if has_budget {
                dev_exts.push(ash::ext::memory_budget::NAME.as_ptr());
            }
            let query_exts = [ash::khr::deferred_host_operations::NAME,
                ash::khr::acceleration_structure::NAME, ash::khr::ray_query::NAME];
            let mut accel_on = vk::PhysicalDeviceAccelerationStructureFeaturesKHR::default()
                .acceleration_structure(true);
            let mut query_on = vk::PhysicalDeviceRayQueryFeaturesKHR::default().ray_query(true);
            let mut query_supported = false;
            if std::env::var_os("LV_NO_MESH_RT").is_none() && query_exts.iter().all(|name| supports(name)) {
                let mut accel = vk::PhysicalDeviceAccelerationStructureFeaturesKHR::default();
                let mut query = vk::PhysicalDeviceRayQueryFeaturesKHR::default();
                let mut features = vk::PhysicalDeviceFeatures2::default().push_next(&mut accel).push_next(&mut query);
                instance.get_physical_device_features2(pdev, &mut features);
                query_supported = query.ray_query == vk::TRUE && accel.acceleration_structure == vk::TRUE
                    && instance.get_physical_device_format_properties(pdev, vk::Format::R32G32B32_SFLOAT)
                        .buffer_features.contains(vk::FormatFeatureFlags::ACCELERATION_STRUCTURE_VERTEX_BUFFER_KHR);
                if query_supported {
                    dev_exts.extend(query_exts.map(|name| name.as_ptr()));
                }
            }
            // (shading a primitive more coarsely than a fragment a pixel)
            let has_rate_ext = supports(ash::khr::fragment_shading_rate::NAME);
            let mut rate_feats = vk::PhysicalDeviceFragmentShadingRateFeaturesKHR::default();
            let mut rate_props = vk::PhysicalDeviceFragmentShadingRatePropertiesKHR::default();
            if has_rate_ext {
                let mut f2 = vk::PhysicalDeviceFeatures2::default().push_next(&mut rate_feats);
                instance.get_physical_device_features2(pdev, &mut f2);
                let mut p2 = vk::PhysicalDeviceProperties2::default().push_next(&mut rate_props);
                instance.get_physical_device_properties2(pdev, &mut p2);
            }
            let coarse_shading = has_rate_ext
                && rate_feats.pipeline_fragment_shading_rate == vk::TRUE
                && rate_feats.primitive_fragment_shading_rate == vk::TRUE
                && rate_props.fragment_shading_rate_with_shader_depth_stencil_writes == vk::TRUE
                && std::env::var_os("LV_NO_COARSE").is_none();
            let mut rate_on = vk::PhysicalDeviceFragmentShadingRateFeaturesKHR::default()
                .pipeline_fragment_shading_rate(true)
                .primitive_fragment_shading_rate(true);
            if coarse_shading {
                dev_exts.push(ash::khr::fragment_shading_rate::NAME.as_ptr());
            }

            let mut feats12 = vk::PhysicalDeviceVulkan12Features::default()
                .buffer_device_address(true)
                .timeline_semaphore(true)
                .host_query_reset(true)
                .shader_int8(true)
                .storage_buffer8_bit_access(true)
                .uniform_and_storage_buffer8_bit_access(true)
                .scalar_block_layout(true);
            let mut feats13 = vk::PhysicalDeviceVulkan13Features::default()
                .synchronization2(true)
                // (particles are drawn without a render pass object)
                .dynamic_rendering(true)
                // (what `discard` in a fragment shader compiles to)
                .shader_demote_to_helper_invocation(true)
                .maintenance4(true);
            let feats = vk::PhysicalDeviceFeatures::default()
                .shader_int64(true)
                .shader_int16(true)
                // (r16f storage images: the per-pixel stamps)
                .shader_storage_image_extended_formats(true);

            let prios = [1.0f32];
            let qinfos = [vk::DeviceQueueCreateInfo::default()
                .queue_family_index(qfi)
                .queue_priorities(&prios)];
            let mut device_info = vk::DeviceCreateInfo::default()
                .queue_create_infos(&qinfos)
                .enabled_extension_names(&dev_exts)
                .enabled_features(&feats)
                .push_next(&mut feats12)
                .push_next(&mut feats13);
            if coarse_shading {
                device_info = device_info.push_next(&mut rate_on);
            }
            if query_supported {
                device_info = device_info.push_next(&mut accel_on).push_next(&mut query_on);
            }
            let device = instance.create_device(pdev, &device_info, None)?;
            let queue = device.get_device_queue(qfi, 0);

            let cmd_pool = device.create_command_pool(
                &vk::CommandPoolCreateInfo::default()
                    .queue_family_index(qfi)
                    .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
                None,
            )?;

            let allocator = Allocator::new(&AllocatorCreateDesc {
                instance: instance.clone(),
                device: device.clone(),
                physical_device: pdev,
                debug_settings: Default::default(),
                buffer_device_address: true,
                allocation_sizes: Default::default(),
            })?;

            Ok(Self {
                pipelines: pipeline_cache::Cache::new(&device, &props),
                mesh_programs: Default::default(),
                has_budget,
                validation_enabled: !layers.is_empty(),
                triangle_queries: query_supported.then(|| ash::khr::acceleration_structure::Device::new(&instance, &device)),
                coarse_shading,
                entry,
                instance,
                pdev,
                device,
                queue,
                qfi,
                props,
                cmd_pool,
                allocator: ManuallyDrop::new(allocator),
            })
        }
    }

    pub(crate) fn pipeline_cache(&self) -> vk::PipelineCache {
        self.pipelines.raw
    }

    pub fn timestamp_period_ns(&self) -> f64 {
        self.props.limits.timestamp_period as f64
    }

    /// How many bytes of the graphics card's own memory this program can
    /// still have, as the driver reckons it now: what other programs hold
    /// is not ours to take. None if the driver does not say.
    pub fn memory_available(&self) -> Option<u64> {
        if !self.has_budget {
            return None;
        }
        let mut budget = vk::PhysicalDeviceMemoryBudgetPropertiesEXT::default();
        let mut props = vk::PhysicalDeviceMemoryProperties2::default().push_next(&mut budget);
        unsafe { self.instance.get_physical_device_memory_properties2(self.pdev, &mut props) };
        let mp = props.memory_properties;
        // the largest heap that is the card's own
        (0..mp.memory_heap_count as usize)
            .filter(|&i| mp.memory_heaps[i].flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL))
            .max_by_key(|&i| mp.memory_heaps[i].size)
            .map(|i| budget.heap_budget[i].saturating_sub(budget.heap_usage[i]))
    }

    pub(crate) fn device_memory_left(&self) -> String {
        self.memory_available().map_or_else(|| "unreported".to_owned(), |n| format!("{n} bytes"))
    }

    pub fn create_buffer(
        &mut self,
        name: &str,
        size: u64,
        usage: vk::BufferUsageFlags,
        location: MemoryLocation,
    ) -> Result<Buffer> {
        let result = (|| unsafe {
            let buffer = self.device.create_buffer(
                &vk::BufferCreateInfo::default().size(size).usage(usage),
                None,
            )?;
            let requirements = self.device.get_buffer_memory_requirements(buffer);
            let allocation = match self.allocator.allocate(&AllocationCreateDesc {
                name,
                requirements,
                location,
                linear: true,
                allocation_scheme: AllocationScheme::GpuAllocatorManaged,
            }) {
                Ok(allocation) => allocation,
                Err(error) => {
                    self.device.destroy_buffer(buffer, None);
                    return Err(anyhow::Error::new(error));
                }
            };
            if let Err(error) = self.device.bind_buffer_memory(buffer, allocation.memory(), allocation.offset()) {
                self.device.destroy_buffer(buffer, None);
                self.allocator.free(allocation).context("releasing unbound buffer memory")?;
                return Err(error.into());
            }
            if location != MemoryLocation::GpuOnly {
                // (where the driver put what the CPU is to see: on the
                // card, through its small mapped window, or in system
                // memory, which the GPU reaches across the bus)
                log::debug!(
                    "buffer {name}: {:.2} MB, {}",
                    size as f64 / 1e6,
                    if allocation.memory_properties().contains(vk::MemoryPropertyFlags::DEVICE_LOCAL) {
                        "on the card"
                    } else {
                        "in system memory"
                    }
                );
            }
            let device_address = if usage
                .contains(vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS)
            {
                self.device.get_buffer_device_address(
                    &vk::BufferDeviceAddressInfo::default().buffer(buffer),
                )
            } else {
                0
            };
            Ok(Buffer {
                raw: buffer,
                allocation: Some(allocation),
                size,
                device_address,
            })
        })();
        result.with_context(|| {
            format!("creating buffer {name:?} ({size} bytes, {location:?}), available device-local memory: {}", self.device_memory_left())
        })
    }

    pub fn create_storage_image(
        &mut self,
        name: &str,
        width: u32,
        height: u32,
        format: vk::Format,
        usage: vk::ImageUsageFlags,
    ) -> Result<Image> {
        self.create_image(name, vk::ImageType::TYPE_2D, vk::Extent3D { width, height, depth: 1 },
            format, usage, vk::ImageAspectFlags::COLOR)
    }

    /// A depth buffer to draw into.
    pub fn create_depth_image(&mut self, name: &str, width: u32, height: u32) -> Result<Image> {
        self.create_image(
            name,
            vk::ImageType::TYPE_2D,
            vk::Extent3D { width, height, depth: 1 },
            vk::Format::D32_SFLOAT,
            // (and to read from: the gases are laid over what is drawn
            // into it - gas.rs)
            vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT | vk::ImageUsageFlags::SAMPLED,
            vk::ImageAspectFlags::DEPTH,
        )
    }

    fn create_image(
        &mut self,
        name: &str,
        image_type: vk::ImageType,
        extent: vk::Extent3D,
        format: vk::Format,
        usage: vk::ImageUsageFlags,
        aspect: vk::ImageAspectFlags,
    ) -> Result<Image> {
        let vk::Extent3D { width, height, depth } = extent;
        let (view_type, limit) = if image_type == vk::ImageType::TYPE_3D {
            (vk::ImageViewType::TYPE_3D, self.props.limits.max_image_dimension3_d)
        } else {
            (vk::ImageViewType::TYPE_2D, self.props.limits.max_image_dimension2_d)
        };
        anyhow::ensure!([width, height, depth].iter().all(|&n| n > 0 && n <= limit),
            "invalid dimensions for image {name:?}: {width} × {height} × {depth} (device limit {limit})");
        let result = (|| unsafe {
            let image = self.device.create_image(
                &vk::ImageCreateInfo::default()
                    .image_type(image_type)
                    .format(format)
                    .extent(extent)
                    .mip_levels(1)
                    .array_layers(1)
                    .samples(vk::SampleCountFlags::TYPE_1)
                    .tiling(vk::ImageTiling::OPTIMAL)
                    .usage(usage)
                    .initial_layout(vk::ImageLayout::UNDEFINED),
                None,
            )?;
            let requirements = self.device.get_image_memory_requirements(image);
            let allocation = match self.allocator.allocate(&AllocationCreateDesc {
                name,
                requirements,
                location: MemoryLocation::GpuOnly,
                linear: false,
                allocation_scheme: AllocationScheme::GpuAllocatorManaged,
            }) {
                Ok(allocation) => allocation,
                Err(error) => {
                    self.device.destroy_image(image, None);
                    return Err(anyhow::Error::new(error));
                }
            };
            let view = self.device.bind_image_memory(image, allocation.memory(), allocation.offset())
                .and_then(|()| self.device.create_image_view(
                    &vk::ImageViewCreateInfo::default()
                        .image(image)
                        .view_type(view_type)
                        .format(format)
                        .subresource_range(vk::ImageSubresourceRange::default()
                            .aspect_mask(aspect).level_count(1).layer_count(1)),
                    None,
                ));
            match view {
                Ok(view) => Ok(Image { raw: image, view, allocation: Some(allocation), width, height, format }),
                Err(error) => {
                    self.device.destroy_image(image, None);
                    self.allocator.free(allocation).context("releasing failed image allocation")?;
                    Err(error.into())
                }
            }
        })();
        result.with_context(|| format!(
            "creating image {name:?} ({width} × {height} × {depth}, {format:?}), available device-local memory: {}",
            self.device_memory_left()))
    }

    /// A 3D image of `dims` cells holding `data` (rgba8), to be sampled:
    /// left in the layout SHADER_READ_ONLY_OPTIMAL.
    pub fn create_volume_rgba8(&mut self, name: &str, dims: [u32; 3], data: &[u8]) -> Result<Image> {
        let bytes = dims.iter().try_fold(4usize, |size, &n| size.checked_mul(n as usize));
        anyhow::ensure!(!dims.contains(&0) && bytes == Some(data.len()),
            "invalid RGBA8 volume {name:?}: {dims:?} with {} bytes", data.len());
        let extent = vk::Extent3D { width: dims[0], height: dims[1], depth: dims[2] };
        let image = self.create_image(name, vk::ImageType::TYPE_3D, extent, vk::Format::R8G8B8A8_UNORM,
            vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST, vk::ImageAspectFlags::COLOR)?;
        if let Err(error) = self.upload_volume_rgba8(image.raw, extent, data) {
            self.destroy_image(image);
            return Err(error).with_context(|| format!("uploading RGBA8 volume {name:?} {dims:?}"));
        }
        Ok(image)
    }

    fn upload_volume_rgba8(&mut self, image: vk::Image, extent: vk::Extent3D, data: &[u8]) -> Result<()> {
        let range = vk::ImageSubresourceRange::default().aspect_mask(vk::ImageAspectFlags::COLOR)
            .level_count(1).layer_count(1);
        let mut staging = self.create_buffer(
            "volume-staging",
            data.len() as u64,
            vk::BufferUsageFlags::TRANSFER_SRC,
            MemoryLocation::CpuToGpu,
        )?;
        let Some(mapped) = staging.mapped_slice_mut().and_then(|bytes| bytes.get_mut(..data.len())) else {
            self.destroy_buffer(staging);
            anyhow::bail!("staging mapping is smaller than the volume");
        };
        mapped.copy_from_slice(data);
        let src = staging.raw;
        let upload = self.one_shot(|d, cb| unsafe {
            let to = |old, new, sa, da, ss, ds| {
                let b = [vk::ImageMemoryBarrier2::default()
                    .old_layout(old)
                    .new_layout(new)
                    .src_access_mask(sa)
                    .dst_access_mask(da)
                    .src_stage_mask(ss)
                    .dst_stage_mask(ds)
                    .image(image)
                    .subresource_range(range)];
                d.cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().image_memory_barriers(&b));
            };
            to(
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                vk::AccessFlags2::NONE,
                vk::AccessFlags2::TRANSFER_WRITE,
                vk::PipelineStageFlags2::NONE,
                vk::PipelineStageFlags2::COPY,
            );
            d.cmd_copy_buffer_to_image(
                cb,
                src,
                image,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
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
                    image_extent: extent,
                }],
            );
            to(
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                vk::AccessFlags2::TRANSFER_WRITE,
                vk::AccessFlags2::SHADER_READ,
                vk::PipelineStageFlags2::COPY,
                vk::PipelineStageFlags2::ALL_COMMANDS,
            );
        });
        self.destroy_buffer(staging);
        upload
    }

    pub fn destroy_buffer(&mut self, mut buf: Buffer) {
        unsafe {
            self.device.destroy_buffer(buf.raw, None);
            if let Some(a) = buf.allocation.take() {
                let _ = self.allocator.free(a);
            }
        }
    }

    pub fn destroy_image(&mut self, mut img: Image) {
        unsafe {
            self.device.destroy_image_view(img.view, None);
            self.device.destroy_image(img.raw, None);
            if let Some(a) = img.allocation.take() {
                let _ = self.allocator.free(a);
            }
        }
    }

    pub(crate) fn compiler(&self) -> Compiler {
        Compiler {
            device: self.device.clone(),
            cache: self.pipeline_cache(),
            coarse_shading: self.coarse_shading,
            triangle_queries: self.triangle_queries.is_some(),
        }
    }

    pub fn create_shader_module(&self, spv: &[u8]) -> Result<vk::ShaderModule> {
        self.compiler().create_shader_module(spv)
    }

    pub(crate) fn surface_pipeline(
        &self, vert: &[u8], frag: &[u8],
        create: impl FnOnce(&[vk::PipelineShaderStageCreateInfo<'_>]) -> std::result::Result<Vec<vk::Pipeline>, (Vec<vk::Pipeline>, vk::Result)>,
    ) -> Result<vk::Pipeline> {
        self.compiler().surface_pipeline(vert, frag, create)
    }
}

/// Pipeline construction needs no mutable allocator, command pool or queue.
/// A task borrowing these handles must be joined before layout and device
/// teardown. MeshPrograms owns the outstanding handles on this Gpu.
pub(crate) struct Compiler {
    pub device: ash::Device,
    pub cache: vk::PipelineCache,
    pub coarse_shading: bool,
    pub triangle_queries: bool,
}

impl Compiler {
    pub(crate) fn create_shader_module(&self, spv: &[u8]) -> Result<vk::ShaderModule> {
        anyhow::ensure!(spv.len() % 4 == 0, "SPIR-V not 4-byte aligned");
        let words: Vec<u32> = spv
            .chunks_exact(4)
            .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        unsafe {
            Ok(self
                .device
                .create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&words), None)?)
        }
    }

    pub(crate) fn surface_pipeline(
        &self, vert: &[u8], frag: &[u8],
        create: impl FnOnce(&[vk::PipelineShaderStageCreateInfo<'_>]) -> std::result::Result<Vec<vk::Pipeline>, (Vec<vk::Pipeline>, vk::Result)>,
    ) -> Result<vk::Pipeline> {
        let vs = self.create_shader_module(vert)?;
        unsafe {
            let fs = match self.create_shader_module(frag) {
                Ok(shader) => shader,
                Err(error) => { self.device.destroy_shader_module(vs, None); return Err(error); }
            };
            let stages = [(vk::ShaderStageFlags::VERTEX, vs), (vk::ShaderStageFlags::FRAGMENT, fs)]
                .map(|(stage, module)| vk::PipelineShaderStageCreateInfo::default().stage(stage).module(module).name(c"main"));
            let result = create(&stages);
            self.device.destroy_shader_module(fs, None);
            self.device.destroy_shader_module(vs, None);
            match result {
                Ok(pipelines) => Ok(pipelines[0]),
                Err((partial, error)) => {
                    for pipeline in partial { self.device.destroy_pipeline(pipeline, None); }
                    Err(error.into())
                }
            }
        }
    }

}

impl Gpu {
    /// Record + submit a one-shot command buffer and wait for completion.
    pub fn one_shot<F: FnOnce(&ash::Device, vk::CommandBuffer)>(&self, f: F) -> Result<()> {
        unsafe {
            let cb = self.device.allocate_command_buffers(
                &vk::CommandBufferAllocateInfo::default()
                    .command_pool(self.cmd_pool)
                    .level(vk::CommandBufferLevel::PRIMARY)
                    .command_buffer_count(1),
            )?[0];
            let mut transfer = Transfer {
                device: &self.device, pool: self.cmd_pool, cb, fence: vk::Fence::null(),
            };
            self.device.begin_command_buffer(
                cb,
                &vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
            )?;
            f(&self.device, cb);
            self.device.end_command_buffer(cb)?;
            transfer.fence = self.device.create_fence(&vk::FenceCreateInfo::default(), None)?;
            self.device.queue_submit(
                self.queue,
                &[vk::SubmitInfo::default().command_buffers(std::slice::from_ref(&cb))],
                transfer.fence,
            )?;
            if let Err(error) = self.device.wait_for_fences(&[transfer.fence], true, u64::MAX) {
                // A host-side wait failure need not mean that the queue stopped using the staging buffer.
                if error != vk::Result::ERROR_DEVICE_LOST {
                    loop {
                        match self.device.queue_wait_idle(self.queue) {
                            Ok(()) | Err(vk::Result::ERROR_DEVICE_LOST) => break,
                            Err(_) => match self.device.get_fence_status(transfer.fence) {
                                Ok(true) | Err(vk::Result::ERROR_DEVICE_LOST) => break,
                                _ => std::thread::sleep(std::time::Duration::from_millis(1)),
                            },
                        }
                    }
                }
                return Err(error.into());
            }
            Ok(())
        }
    }

    /// Upload data into a GPU-only buffer via a staging buffer.
    pub fn upload_to_buffer(&mut self, dst: &Buffer, offset: u64, data: &[u8]) -> Result<()> {
        // Vulkan copies and staging allocations require a nonzero size.
        if data.is_empty() {
            return Ok(());
        }
        anyhow::ensure!(offset <= dst.size && data.len() as u64 <= dst.size - offset,
            "upload of {} bytes at offset {offset} exceeds {}-byte buffer", data.len(), dst.size);
        let mut staging = self.create_buffer(
            "staging",
            data.len() as u64,
            vk::BufferUsageFlags::TRANSFER_SRC,
            MemoryLocation::CpuToGpu,
        )?;
        let result = (|| -> Result<()> {
            staging
                .mapped_slice_mut()
                .and_then(|mapped| mapped.get_mut(..data.len()))
                .context("staging mapping is smaller than the upload")?
                .copy_from_slice(data);
            let (src_raw, dst_raw, len) = (staging.raw, dst.raw, data.len() as u64);
            self.one_shot(|d, cb| unsafe {
                d.cmd_copy_buffer(
                    cb,
                    src_raw,
                    dst_raw,
                    &[vk::BufferCopy {
                        src_offset: 0,
                        dst_offset: offset,
                        size: len,
                    }],
                );
            })?;
            Ok(())
        })();
        self.destroy_buffer(staging);
        result.with_context(|| format!("uploading {} bytes at offset {offset}, available device-local memory: {}",
            data.len(), self.device_memory_left()))
    }
}

// An immediate command may fail at begin, end, fence creation or submission.
struct Transfer<'a> {
    device: &'a ash::Device,
    pool: vk::CommandPool,
    cb: vk::CommandBuffer,
    fence: vk::Fence,
}

impl Drop for Transfer<'_> {
    fn drop(&mut self) {
        unsafe {
            self.device.destroy_fence(self.fence, None);
            self.device.free_command_buffers(self.pool, &[self.cb]);
        }
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        unsafe {
            let _ = self.device.device_wait_idle();
            self.mesh_programs.destroy(&self.device);
            self.pipelines.destroy(&self.device, &self.props);
            self.device.destroy_command_pool(self.cmd_pool, None);
            ManuallyDrop::drop(&mut self.allocator);
            self.device.destroy_device(None);
            self.instance.destroy_instance(None);
        }
    }
}

pub struct Buffer {
    pub raw: vk::Buffer,
    pub allocation: Option<Allocation>,
    pub size: u64,
    pub device_address: u64,
}

impl Buffer {
    pub fn mapped_slice_mut(&mut self) -> Option<&mut [u8]> {
        self.allocation.as_mut()?.mapped_slice_mut()
    }
    pub fn mapped_slice(&self) -> Option<&[u8]> {
        self.allocation.as_ref()?.mapped_slice()
    }
}

pub struct Image {
    pub raw: vk::Image,
    pub view: vk::ImageView,
    pub allocation: Option<Allocation>,
    pub width: u32,
    pub height: u32,
    pub format: vk::Format,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{gpu_world::GpuWorld, world::{GpuNode, World}};

    #[test]
    #[ignore = "requires a Vulkan device"]
    fn failed_image_construction_allows_a_new_volume_and_depth_target() -> Result<()> {
        let mut gpu = Gpu::new(false)?;
        let live = |gpu: &Gpu| gpu.allocator.generate_report().allocations.len();
        let before = live(&gpu);
        for dims in [[0, 1, 1], [65_536, 65_536, 1], [u32::MAX; 3], [2, 1, 1]] {
            let error = gpu.create_volume_rgba8("invalid volume", dims, &[]).err()
                .context("accepted invalid volume")?;
            assert!(error.to_string().contains("invalid RGBA8 volume"));
        }
        assert!(gpu.create_depth_image("empty", 0, 64).is_err());
        if gpu.props.device_type == vk::PhysicalDeviceType::DISCRETE_GPU
            && gpu.props.limits.max_image_dimension2_d >= 16_384
            && gpu.memory_available().is_some_and(|free| free < 3 << 30)
        {
            match gpu.create_storage_image("large target", 16_384, 16_384,
                vk::Format::R32G32B32A32_SFLOAT, vk::ImageUsageFlags::STORAGE)
            {
                Ok(overcommitted) => gpu.destroy_image(overcommitted),
                Err(error) => {
                    let message = format!("{error:#}");
                    assert!(message.contains("large target") && message.contains("16384"), "{message}");
                    eprintln!("driver image allocation failure: {message}");
                }
            }
        }
        assert_eq!(live(&gpu), before);
        let volume = gpu.create_volume_rgba8("cloud", [2, 3, 1], &[47; 24])?;
        let depth = gpu.create_depth_image("depth", 32, 16)?;
        assert_eq!(live(&gpu), before + 2);
        gpu.destroy_image(depth);
        gpu.destroy_image(volume);
        assert_eq!(live(&gpu), before);
        Ok(())
    }

    // Run with LONGVOXEL_VALIDATE=1 cargo test -p voxel-engine --lib
    // failed_world_construction_releases_buffers_for_the_next_upload -- --ignored --nocapture
    #[test]
    #[ignore = "requires a Vulkan device"]
    fn failed_world_construction_releases_buffers_for_the_next_upload() -> Result<()> {
        let mut gpu = Gpu::new(false)?;
        let mut world = World {
            material_pairs: false,
            nodes: vec![GpuNode { mask: [0; 2], base: 0, meta: 0 }],
            materials_packed: vec![0], normals_packed: vec![0; 2],
            root_size_vox: 4, material_count: 0, prefabs: None,
        };
        let live_allocations = |gpu: &Gpu| gpu.allocator.generate_report().allocations.len();
        let before = live_allocations(&gpu);
        // The two earlier uploads succeeded. The third exceeds the allocated normals buffer.
        let failed = GpuWorld::new(&mut gpu, &world, 1, 4);
        let error = failed.err().context("expected an oversized initial upload to fail")?;
        assert!(format!("{error:#}").contains("uploading 8 bytes of world normals"), "{error:#}");
        assert_eq!(live_allocations(&gpu), before);
        world.normals_packed.truncate(1);

        // On a memory-constrained dedicated card, attempt a real allocation after the nodes
        // buffer. Skip this part on hardware that might actually have room for the request.
        if gpu.props.device_type == vk::PhysicalDeviceType::DISCRETE_GPU &&
            gpu.memory_available().is_some_and(|free| free < 3 << 30)
        {
            match GpuWorld::new(&mut gpu, &world, 1, u32::MAX - 3) {
                Err(error) => {
                    let message = format!("{error:#}");
                    assert!(message.contains("buffer \"materials\"") && message.contains("4294967292 bytes"), "{message}");
                    eprintln!("driver allocation failure: {message}");
                }
                // A driver may overcommit a request exceeding its instantaneous budget.
                Ok(overcommitted) => overcommitted.destroy(&mut gpu),
            }
            assert_eq!(live_allocations(&gpu), before);
        }
        let ready = GpuWorld::new(&mut gpu, &world, 1, 4)?;
        assert_eq!(live_allocations(&gpu), before + 4);
        ready.destroy(&mut gpu);
        assert_eq!(live_allocations(&gpu), before);
        Ok(())
    }
}
