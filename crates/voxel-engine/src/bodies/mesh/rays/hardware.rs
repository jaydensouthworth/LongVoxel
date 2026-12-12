//! Optional Vulkan inline queries for the same camera-relative triangles.
//! One geometry per actor keeps the hit-to-palette mapping direct. A
//! single identity instance references the entire set in the bottom tree.
//! Both trees and the aligned build workspace share one device allocation.
use super::{Range, Slot};
use crate::gpu::{Buffer, Gpu};
use anyhow::{ensure, Context, Result};
use ash::{khr::acceleration_structure::Device, vk};
use gpu_allocator::MemoryLocation;
use std::sync::atomic::{AtomicU8, Ordering};

type Geometry = vk::AccelerationStructureGeometryKHR<'static>;
type Kind = vk::AccelerationStructureTypeKHR;
type Build<'a> = vk::AccelerationStructureBuildGeometryInfoKHR<'a>;
type Steps = vk::AccelerationStructureBuildRangeInfoKHR;
type Address = vk::DeviceOrHostAddressConstKHR;
type Usage = vk::BufferUsageFlags;

const BUDGET: u64 = 192 << 20;

pub(in crate::bodies::mesh) fn input_usage(gpu: &Gpu) -> Usage {
    if gpu.triangle_queries.is_some() {
        Usage::ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_KHR | Usage::SHADER_DEVICE_ADDRESS
    } else {
        Usage::empty()
    }
}

fn triangles(positions: u64, max_vertex: u32, indices: u64) -> Geometry {
    let triangles = vk::AccelerationStructureGeometryTrianglesDataKHR::default()
        .vertex_format(vk::Format::R32G32B32_SFLOAT)
        .vertex_data(Address {
            device_address: positions,
        })
        .vertex_stride(16)
        .max_vertex(max_vertex)
        .index_type(vk::IndexType::UINT32)
        .index_data(Address {
            device_address: indices,
        });
    Geometry::default()
        .geometry_type(vk::GeometryTypeKHR::TRIANGLES)
        .geometry(vk::AccelerationStructureGeometryDataKHR { triangles })
        .flags(vk::GeometryFlagsKHR::OPAQUE)
}

fn instance(address: u64) -> Geometry {
    let instances = vk::AccelerationStructureGeometryInstancesDataKHR::default().data(Address {
        device_address: address,
    });
    Geometry::default()
        .geometry_type(vk::GeometryTypeKHR::INSTANCES)
        .geometry(vk::AccelerationStructureGeometryDataKHR { instances })
}

fn recipe(kind: Kind, geometry: &[Geometry]) -> Build<'_> {
    let mut flags = vk::BuildAccelerationStructureFlagsKHR::PREFER_FAST_BUILD;
    if kind == Kind::BOTTOM_LEVEL {
        flags |= vk::BuildAccelerationStructureFlagsKHR::ALLOW_UPDATE;
    }
    Build::default()
        .ty(kind)
        .geometries(geometry)
        .flags(flags)
        .mode(vk::BuildAccelerationStructureModeKHR::BUILD)
}

fn sizes(device: &Device, build: &Build, counts: &[u32]) -> (u64, u64) {
    let mut s = vk::AccelerationStructureBuildSizesInfoKHR::default();
    unsafe {
        device.get_acceleration_structure_build_sizes(
            vk::AccelerationStructureBuildTypeKHR::DEVICE,
            build,
            counts,
            &mut s,
        );
    }
    (
        s.acceleration_structure_size,
        s.build_scratch_size.max(s.update_scratch_size),
    )
}

fn steps(n: u32) -> Steps {
    Steps::default().primitive_count(n)
}

#[derive(Default)]
pub(super) struct Plan {
    // The index address uniquely identifies an installed, immutable
    // triangle list, including its vertex count and layout.
    indices: Vec<u32>,
    geometries: Vec<Geometry>,
    counts: Vec<u32>,
    steps: Vec<Steps>,
    pub(super) active: bool,
}

// A recorded build may never reach the queue. Only a confirmed submission
// can supply the source for an update. On a dropped frame or with a caller
// that doesn't confirm submissions, the next frame rebuilds from scratch.
#[derive(Default)]
struct History {
    state: AtomicU8,
    indices: Vec<u32>,
}

impl History {
    const READY: u8 = 3;

    fn record(&self, parity: usize, indices: &[u32]) -> bool {
        let previous = self.state.swap(1 + parity as u8, Ordering::Relaxed);
        previous == Self::READY && self.indices == indices
    }

    fn confirm(&mut self, parity: usize, indices: &[u32]) {
        if *self.state.get_mut() == 1 + parity as u8 {
            self.indices.clear();
            self.indices.extend_from_slice(indices);
            *self.state.get_mut() = Self::READY;
        }
    }

    fn reuse(&mut self, parity: usize) {
        if *self.state.get_mut() == 1 + parity as u8 {
            *self.state.get_mut() = 0;
        }
    }
}

pub(super) struct Hardware {
    history: History,
    device: Device,
    storage: Buffer,
    instance: Buffer,
    top: vk::AccelerationStructureKHR,
    bottom: vk::AccelerationStructureKHR,
    address: u64,
    build_address: u64,
    bottom_bytes: u64,
    build_bytes: u64,
    geometry_limit: u64,
    primitive_limit: u64,
    vertices: u64,
    indices: u64,
}

impl Hardware {
    pub(super) fn new(
        gpu: &mut Gpu,
        ranges: &[Range],
        capacity: usize,
        vertices: u64,
        indices: u64,
    ) -> Result<Self> {
        let device = gpu
            .triangle_queries
            .clone()
            .context("inline ray queries unavailable")?;
        let mut limits = vk::PhysicalDeviceAccelerationStructurePropertiesKHR::default();
        unsafe {
            let mut props = vk::PhysicalDeviceProperties2::default().push_next(&mut limits);
            gpu.instance
                .get_physical_device_properties2(gpu.pdev, &mut props);
        }
        let alignment = u64::from(limits.min_acceleration_structure_scratch_offset_alignment);
        ensure!(
            alignment.is_power_of_two() && limits.max_instance_count >= 1,
            "unsupported build limits"
        );
        let (top_bytes, top_workspace) =
            sizes(&device, &recipe(Kind::TOP_LEVEL, &[instance(0)]), &[1]);
        let bottom_offset = top_bytes.next_multiple_of(256);
        // Estimate from the most triangles per joint. Confirm the actual
        // geometry list against both device limits and byte sizes on upload.
        let worst = ranges
            .iter()
            .max_by_key(|r| r.ray.triangles.div_ceil(r.joints))
            .unwrap();
        let per = worst.ray.triangles;
        let mut copies = (capacity / worst.joints as usize)
            .max(1)
            .min(limits.max_geometry_count as usize)
            .min(4096)
            .min((limits.max_primitive_count / u64::from(per)) as usize);
        let budget = gpu
            .memory_available()
            .map_or(BUDGET, |bytes| BUDGET.min(bytes / 8));
        let (bottom_bytes, build_bytes, total) = loop {
            ensure!(copies > 0, "mesh exceeds the inline query memory budget");
            let g = vec![triangles(0, worst.ray.vertices - 1, 0); copies];
            let (bytes, workspace) =
                sizes(&device, &recipe(Kind::BOTTOM_LEVEL, &g), &vec![per; copies]);
            let build = workspace.max(top_workspace);
            let total = bottom_offset + bytes + alignment + build;
            if total <= budget {
                break (bytes, build, total);
            }
            copies /= 2;
        };
        let storage = gpu.create_buffer(
            "mesh-query",
            total,
            Usage::ACCELERATION_STRUCTURE_STORAGE_KHR
                | Usage::STORAGE_BUFFER
                | Usage::SHADER_DEVICE_ADDRESS,
            MemoryLocation::GpuOnly,
        )?;
        let mut top = vk::AccelerationStructureKHR::null();
        let mut bottom = vk::AccelerationStructureKHR::null();
        let mut instance = None;
        let create = |ty, offset, size| unsafe {
            device.create_acceleration_structure(
                &vk::AccelerationStructureCreateInfoKHR::default()
                    .ty(ty)
                    .buffer(storage.raw)
                    .offset(offset)
                    .size(size),
                None,
            )
        };
        let address = |handle| unsafe {
            device.get_acceleration_structure_device_address(
                &vk::AccelerationStructureDeviceAddressInfoKHR::default()
                    .acceleration_structure(handle),
            )
        };
        let result = (|| -> Result<()> {
            bottom = create(Kind::BOTTOM_LEVEL, bottom_offset, bottom_bytes)?;
            top = create(Kind::TOP_LEVEL, 0, top_bytes)?;
            let flags = input_usage(gpu);
            let inst = instance.insert(gpu.create_buffer(
                "mesh-query-instance",
                64,
                flags,
                MemoryLocation::CpuToGpu,
            )?);
            let reference = address(bottom);
            // VkAccelerationStructureInstanceKHR. Row-major identity,
            // mask 0xff, custom and shader record indices both zero.
            let mut words = [0u32; 16];
            for i in [0, 5, 10] {
                words[i] = 1f32.to_bits();
            }
            words[12] = 0xff00_0000;
            words[14] = reference as u32;
            words[15] = (reference >> 32) as u32;
            super::write(inst, 0, bytemuck::bytes_of(&words))?;
            Ok(())
        })();
        if let Err(e) = result {
            if let Some(b) = instance {
                gpu.destroy_buffer(b);
            }
            unsafe {
                device.destroy_acceleration_structure(top, None);
                device.destroy_acceleration_structure(bottom, None);
            }
            gpu.destroy_buffer(storage);
            return Err(e);
        }
        let build_address =
            (storage.device_address + bottom_offset + bottom_bytes).next_multiple_of(alignment);
        let address = address(top);
        log::info!(
            "mesh inline queries, {:.1} MiB build and traversal storage",
            total as f64 / (1 << 20) as f64
        );
        Ok(Self {
            history: History::default(),
            device,
            storage,
            instance: instance.unwrap(),
            top,
            bottom,
            address,
            build_address,
            bottom_bytes,
            build_bytes,
            geometry_limit: limits.max_geometry_count,
            primitive_limit: limits.max_primitive_count,
            vertices,
            indices,
        })
    }

    pub(super) fn destroy(self, gpu: &mut Gpu) {
        unsafe {
            self.device.destroy_acceleration_structure(self.top, None);
            self.device
                .destroy_acceleration_structure(self.bottom, None);
        }
        gpu.destroy_buffer(self.instance);
        gpu.destroy_buffer(self.storage);
    }

    /// Return the header for the shader. A zero flag uses the portable tree.
    pub(super) fn plan(&self, slot: &mut Slot, records: &[[u32; 8]], actors: u32) -> [u32; 4] {
        let plan = &mut slot.plan;
        let header = [self.address as u32, (self.address >> 32) as u32, actors, 1];
        // Geometry addresses are fixed for the lifetime of this table.
        // Skinning offsets depend only on the ordered triangle lists.
        if plan.active
            && plan
                .indices
                .iter()
                .copied()
                .eq(records.iter().map(|r| r[1]))
        {
            return header;
        }
        plan.active = false;
        if records.is_empty() || records.len() as u64 > self.geometry_limit {
            return [0; 4];
        }
        let mut count = 0u64;
        plan.indices.clear();
        plan.geometries.clear();
        plan.counts.clear();
        plan.steps.clear();
        for &[_, idx, n, _, pos, verts, nodes, _] in records {
            count += u64::from(n);
            if nodes == 0 || count > self.primitive_limit {
                return [0; 4];
            }
            plan.indices.push(idx);
            plan.geometries.push(triangles(
                self.vertices + u64::from(pos) * 16,
                verts - 1,
                self.indices + u64::from(idx) * 4,
            ));
            plan.counts.push(n);
            plan.steps.push(steps(n));
        }
        let build = recipe(Kind::BOTTOM_LEVEL, &plan.geometries);
        let (bottom, build) = sizes(&self.device, &build, &plan.counts);
        if bottom > self.bottom_bytes || build > self.build_bytes {
            return [0; 4];
        }
        plan.active = true;
        header
    }

    pub(super) fn confirm(&mut self, parity: usize, plan: &Plan) {
        self.history.confirm(parity, &plan.indices);
    }

    pub(super) fn reuse(&mut self, parity: usize) {
        self.history.reuse(parity);
    }

    pub(super) fn record(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        parity: usize,
        plan: &Plan,
    ) {
        use vk::{AccessFlags2 as A, PipelineStageFlags2 as S};
        let build = S::ACCELERATION_STRUCTURE_BUILD_KHR;
        let reads = A::ACCELERATION_STRUCTURE_READ_KHR;
        let writes = A::ACCELERATION_STRUCTURE_WRITE_KHR;
        let users = S::COMPUTE_SHADER | S::FRAGMENT_SHADER;
        let sync = |from, src, to, dst| unsafe {
            let b = [vk::MemoryBarrier2::default()
                .src_stage_mask(from)
                .src_access_mask(src)
                .dst_stage_mask(to)
                .dst_access_mask(dst)];
            d.cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().memory_barriers(&b));
        };
        // Skin writes precede the build. The last dispatch and fragments
        // must also have released their references to the previous frame.
        sync(
            users | build,
            A::SHADER_STORAGE_WRITE | reads | writes,
            build,
            reads | writes | A::SHADER_READ,
        );
        let update = self.history.record(parity, &plan.indices);
        let dispatch = |kind, geometry: &[Geometry], dst, steps: &[Steps]| unsafe {
            let mut build = recipe(kind, geometry);
            if update && kind == Kind::BOTTOM_LEVEL {
                build = build
                    .src_acceleration_structure(dst)
                    .mode(vk::BuildAccelerationStructureModeKHR::UPDATE);
            }
            let info =
                [build
                    .dst_acceleration_structure(dst)
                    .scratch_data(vk::DeviceOrHostAddressKHR {
                        device_address: self.build_address,
                    })];
            self.device
                .cmd_build_acceleration_structures(cb, &info, &[steps]);
        };
        dispatch(
            Kind::BOTTOM_LEVEL,
            &plan.geometries,
            self.bottom,
            &plan.steps,
        );
        // Reuse scratch and consume the bottom tree in the instance build.
        sync(build, reads | writes, build, reads | writes);
        dispatch(
            Kind::TOP_LEVEL,
            &[instance(self.instance.device_address)],
            self.top,
            &[steps(1)],
        );
        sync(build, writes, users, reads);
    }
}

#[cfg(test)]
mod tests {
    use super::History;

    #[test]
    fn only_submitted_compatible_triangle_lists_can_be_updated() {
        let mut history = History::default();
        assert!(!history.record(0, &[7, 9]));
        // Recording alone, and a stale confirmation from another parity,
        // must leave the next frame independent of that command buffer.
        history.confirm(1, &[7, 9]);
        assert!(!history.record(1, &[7, 9]));
        history.confirm(1, &[7, 9]);
        assert!(history.record(0, &[7, 9]));
        history.confirm(0, &[7, 9]);
        assert!(!history.record(1, &[9, 7]));
        history.confirm(1, &[9, 7]);
        assert!(!history.record(0, &[9]));
        history.confirm(0, &[9]);
        assert!(history.record(1, &[9]));
        history.reuse(1);
        history.confirm(1, &[9, 7]);
        assert!(!history.record(0, &[9, 7]));
    }
}
