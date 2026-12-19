//! An allocation worker may create and destroy private buffers. Never
//! give it a queue, a command pool, or a frame's mapped staging pointer.
use super::*;
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Clone)]
pub(crate) struct Buffers {
    device: ash::Device,
    heap: Arc<Mutex<Allocator>>,
    pub(super) families: Option<[u32;2]>,
}

impl Buffers {
    pub(super) fn new(device: &ash::Device, heap: Allocator, families: Option<[u32;2]>) -> Self {
        Self {
            families,
            device: device.clone(),
            heap: Arc::new(Mutex::new(heap)),
        }
    }

    pub(super) fn allocator(&self) -> MutexGuard<'_, Allocator> {
        self.heap.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn create_buffer(
        &self,
        name: &str,
        size: u64,
        usage: vk::BufferUsageFlags,
        location: MemoryLocation,
    ) -> Result<Buffer> {
        unsafe {
            let buffer = self.device.create_buffer(
                &(if let Some(families)=&self.families {
                    vk::BufferCreateInfo::default().sharing_mode(vk::SharingMode::CONCURRENT).queue_family_indices(families)
                }else{ vk::BufferCreateInfo::default() }).size(size).usage(usage),
                None,
            )?;
            let requirements = self.device.get_buffer_memory_requirements(buffer);
            let allocation = match self.allocator().allocate(&AllocationCreateDesc {
                name,
                requirements,
                location,
                linear: true,
                // A single large device buffer can pin most of an
                // allocator block after a frame resize. Keep small and
                // host-visible transfers pooled.
                allocation_scheme: if location == MemoryLocation::GpuOnly
                    && requirements.size >= 8 << 20
                {
                    AllocationScheme::DedicatedBuffer(buffer)
                } else {
                    AllocationScheme::GpuAllocatorManaged
                },
            }) {
                Ok(allocation) => allocation,
                Err(error) => {
                    self.device.destroy_buffer(buffer, None);
                    return Err(anyhow::Error::new(error));
                }
            };
            if let Err(error) =
                self.device
                    .bind_buffer_memory(buffer, allocation.memory(), allocation.offset())
            {
                self.device.destroy_buffer(buffer, None);
                self.allocator()
                    .free(allocation)
                    .context("releasing unbound buffer memory")?;
                return Err(error.into());
            }
            if location != MemoryLocation::GpuOnly {
                // (where the driver put what the CPU is to see: on the
                // card, through its small mapped window, or in system
                // memory, which the GPU reaches across the bus)
                log::debug!(
                    "buffer {name}: {:.2} MB, {}",
                    size as f64 / 1e6,
                    if allocation
                        .memory_properties()
                        .contains(vk::MemoryPropertyFlags::DEVICE_LOCAL)
                    {
                        "on the card"
                    } else {
                        "in system memory"
                    }
                );
            }
            let device_address = if usage.contains(vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS) {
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
        }
    }

    pub fn destroy_buffer(&self, mut buf: Buffer) {
        unsafe {
            self.device.destroy_buffer(buf.raw, None);
            if let Some(a) = buf.allocation.take() {
                let _ = self.allocator().free(a);
            }
        }
    }
}
