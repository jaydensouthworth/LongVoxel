//! Small test-only compute runner. Set 0 is the actual renderer's frame.
//! Shader compilation, queue waits, readback and validation are outside the timers.
use anyhow::{ensure, Context, Result};
use ash::vk;
use gpu_allocator::MemoryLocation;
use std::collections::HashMap;
use std::io::Write;
use std::process::{Command, Stdio};
use voxel_engine::{
    gpu::{Buffer, Gpu},
    renderer::TraceRenderer,
};

const S: vk::ShaderStageFlags = vk::ShaderStageFlags::COMPUTE;
const STORAGE: vk::DescriptorType = vk::DescriptorType::STORAGE_BUFFER;
const BATCH: usize = 4;
const MAX_VARIANTS: usize = 7;
const QUERIES: usize = 2 * BATCH * MAX_VARIANTS;

#[derive(Clone, Copy)]
pub struct Pass {
    pub pipeline: vk::Pipeline,
    pub groups: u32,
    pub args: [u32; 4],
}

pub struct Case<'a> {
    pub name: &'a str,
    pub clear_bytes: u64,
    pub steps: &'a [Pass],
}

impl<'a> Case<'a> {
    pub fn new(name: &'a str, steps: &'a [Pass]) -> Self {
        Self {
            name,
            steps,
            clear_bytes: 0,
        }
    }
}

pub struct Bench<'a> {
    pub gpu: &'a mut Gpu,
    pub frame: vk::DescriptorSet,
    buffers: Vec<Buffer>,
    readback: Option<Buffer>,
    set_layout: vk::DescriptorSetLayout,
    pool: vk::DescriptorPool,
    set: vk::DescriptorSet,
    layout: vk::PipelineLayout,
    pipelines: HashMap<(String, Vec<String>), vk::Pipeline>,
    queries: vk::QueryPool,
    tick_mask: u64,
}

fn barrier(d: &ash::Device, cb: vk::CommandBuffer) {
    let b = vk::MemoryBarrier2::default()
        .src_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
        .src_access_mask(vk::AccessFlags2::MEMORY_WRITE)
        .dst_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
        .dst_access_mask(vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE);
    unsafe { d.cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().memory_barriers(&[b])) };
}

impl<'a> Bench<'a> {
    pub fn new(gpu: &'a mut Gpu, view: &TraceRenderer, sizes: [u64; 4]) -> Result<Self> {
        let bits = unsafe {
            gpu.instance
                .get_physical_device_queue_family_properties(gpu.pdev)
        }[gpu.qfi as usize]
            .timestamp_valid_bits;
        ensure!(bits > 0, "compute queue lacks timestamp support");
        ensure!(
            sizes
                .iter()
                .all(|&s| s <= u64::from(gpu.props.limits.max_storage_buffer_range)),
            "benchmark buffers exceed maxStorageBufferRange"
        );
        let mut b = Self {
            tick_mask: u64::MAX >> (64 - bits),
            gpu,
            frame: vk::DescriptorSet::null(),
            buffers: Vec::new(),
            readback: None,
            set_layout: Default::default(),
            pool: Default::default(),
            set: Default::default(),
            layout: Default::default(),
            pipelines: HashMap::new(),
            queries: Default::default(),
        };
        for size in sizes {
            let usage = vk::BufferUsageFlags::STORAGE_BUFFER
                | vk::BufferUsageFlags::TRANSFER_DST
                | vk::BufferUsageFlags::TRANSFER_SRC;
            b.buffers.push(b.gpu.create_buffer(
                "visibility",
                size,
                usage,
                MemoryLocation::GpuOnly,
            )?);
        }
        b.readback = Some(b.gpu.create_buffer(
            "visibility-read",
            sizes[3],
            vk::BufferUsageFlags::TRANSFER_DST,
            MemoryLocation::GpuToCpu,
        )?);
        let d = &b.gpu.device;
        let bindings = [0, 1, 2, 3].map(|i| {
            vk::DescriptorSetLayoutBinding::default()
                .binding(i)
                .descriptor_type(STORAGE)
                .descriptor_count(1)
                .stage_flags(S)
        });
        unsafe {
            b.set_layout = d.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings),
                None,
            )?;
            let pool_size = vk::DescriptorPoolSize {
                ty: STORAGE,
                descriptor_count: bindings.len() as u32,
            };
            b.pool = d.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .max_sets(1)
                    .pool_sizes(&[pool_size]),
                None,
            )?;
            b.set = d.allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default()
                    .descriptor_pool(b.pool)
                    .set_layouts(&[b.set_layout]),
            )?[0];
            for (i, buf) in b.buffers.iter().enumerate() {
                let info = vk::DescriptorBufferInfo::default()
                    .buffer(buf.raw)
                    .range(buf.size);
                d.update_descriptor_sets(
                    &[vk::WriteDescriptorSet::default()
                        .dst_set(b.set)
                        .dst_binding(i as u32)
                        .descriptor_type(STORAGE)
                        .buffer_info(&[info])],
                    &[],
                );
            }
            b.layout = d.create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default()
                    .set_layouts(&[view.set_layout(), b.set_layout])
                    .push_constant_ranges(&[vk::PushConstantRange::default()
                        .stage_flags(S)
                        .size(16)]),
                None,
            )?;
            b.queries = d.create_query_pool(
                &vk::QueryPoolCreateInfo::default()
                    .query_type(vk::QueryType::TIMESTAMP)
                    .query_count(QUERIES as u32),
                None,
            )?;
        }
        Ok(b)
    }

    pub fn compile(&mut self, source: &str, defines: &[&str]) -> Result<vk::Pipeline> {
        let key = (
            source.to_owned(),
            defines.iter().map(|s| s.to_string()).collect(),
        );
        if let Some(&pipe) = self.pipelines.get(&key) {
            return Ok(pipe);
        }
        let mut cmd = Command::new(std::env::var_os("GLSLC").unwrap_or_else(|| "glslc".into()));
        cmd.args([
            "--target-env=vulkan1.3",
            "-O",
            "-fshader-stage=compute",
            "-I",
            "shaders",
            "-I",
            "tests/visibility",
            "-o",
            "-",
            "-",
        ]);
        for def in defines {
            cmd.arg(format!("-D{def}"));
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .context("start glslc")?;
        child.stdin.take().unwrap().write_all(source.as_bytes())?;
        let output = child.wait_with_output()?;
        ensure!(output.status.success(), "compiling {defines:?}");
        let module = self.gpu.create_shader_module(&output.stdout)?;
        let stage = vk::PipelineShaderStageCreateInfo::default()
            .module(module)
            .stage(S)
            .name(c"main");
        let d = &self.gpu.device;
        unsafe {
            let result = d.create_compute_pipelines(
                vk::PipelineCache::null(),
                &[vk::ComputePipelineCreateInfo::default()
                    .layout(self.layout)
                    .stage(stage)],
                None,
            );
            d.destroy_shader_module(module, None);
            let pipe = result.map_err(|(_, e)| e)?[0];
            self.pipelines.insert(key, pipe);
            Ok(pipe)
        }
    }

    pub fn upload(&mut self, offset: u64, bytes: &[u8]) -> Result<()> {
        self.gpu.upload_to_buffer(&self.buffers[0], offset, bytes)
    }

    pub fn upload_masks(&mut self, masks: &[u64]) -> Result<()> {
        self.gpu
            .upload_to_buffer(&self.buffers[1], 0, bytemuck::cast_slice(masks))
    }

    fn dispatch(&self, cb: vk::CommandBuffer, p: Pass) {
        let d = &self.gpu.device;
        unsafe {
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, p.pipeline);
            d.cmd_push_constants(cb, self.layout, S, 0, bytemuck::bytes_of(&p.args));
            d.cmd_dispatch(cb, p.groups, 1, 1);
        }
    }

    fn bind(&self, cb: vk::CommandBuffer) {
        unsafe {
            self.gpu.device.cmd_bind_descriptor_sets(
                cb,
                vk::PipelineBindPoint::COMPUTE,
                self.layout,
                0,
                &[self.frame, self.set],
                &[],
            )
        };
        barrier(&self.gpu.device, cb);
    }

    fn record(&self, cb: vk::CommandBuffer, case: &Case, query: u32) {
        let d = &self.gpu.device;
        unsafe {
            d.cmd_write_timestamp(cb, vk::PipelineStageFlags::TOP_OF_PIPE, self.queries, query);
            if case.clear_bytes > 0 {
                d.cmd_fill_buffer(cb, self.buffers[2].raw, 0, case.clear_bytes, 0);
                barrier(d, cb);
            }
            for (i, p) in case.steps.iter().enumerate() {
                if i > 0 {
                    barrier(d, cb);
                }
                self.dispatch(cb, *p);
            }
            d.cmd_write_timestamp(
                cb,
                vk::PipelineStageFlags::BOTTOM_OF_PIPE,
                self.queries,
                query + 1,
            );
        }
        barrier(d, cb);
    }

    pub fn read(&self, case: &Case, count: usize) -> Result<Vec<u32>> {
        let dst = self.readback.as_ref().unwrap();
        let bytes = (count * 4) as u64;
        ensure!(bytes <= dst.size);
        self.gpu.one_shot(|d, cb| unsafe {
            self.bind(cb);
            d.cmd_reset_query_pool(cb, self.queries, 0, 2);
            // A skipped store must never inherit the preceding reference.
            d.cmd_fill_buffer(cb, self.buffers[3].raw, 0, self.buffers[3].size, 0xdeadbeef);
            barrier(d, cb);
            self.record(cb, case, 0);
            d.cmd_copy_buffer(
                cb,
                self.buffers[3].raw,
                dst.raw,
                &[vk::BufferCopy::default().size(bytes)],
            );
            let b = vk::MemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::COPY)
                .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                .dst_stage_mask(vk::PipelineStageFlags2::HOST)
                .dst_access_mask(vk::AccessFlags2::HOST_READ);
            d.cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().memory_barriers(&[b]));
        })?;
        Ok(bytemuck::cast_slice(&dst.mapped_slice().unwrap()[..bytes as usize]).to_vec())
    }

    // ABBA ordering with one warmup batch. Each case is complete before
    // the next begins. Re-use the same device buffers and descriptors.
    pub fn measure(&self, label: &str, cases: &[Case], rounds: usize) -> Result<Vec<f64>> {
        ensure!((1..=MAX_VARIANTS).contains(&cases.len()));
        let mut samples = vec![Vec::new(); cases.len()];
        let order: Vec<_> = (0..BATCH)
            .flat_map(|j| {
                (0..cases.len()).map(move |i| if j % 2 == 0 { i } else { cases.len() - 1 - i })
            })
            .collect();
        let mut ticks = vec![0u64; 2 * order.len()];
        for batch in 0..=rounds.div_ceil(BATCH) {
            self.gpu.one_shot(|d, cb| unsafe {
                self.bind(cb);
                d.cmd_reset_query_pool(cb, self.queries, 0, ticks.len() as u32);
                for (k, &i) in order.iter().enumerate() {
                    self.record(cb, &cases[i], (2 * k) as u32);
                }
            })?;
            unsafe {
                self.gpu.device.get_query_pool_results(
                    self.queries,
                    0,
                    &mut ticks,
                    vk::QueryResultFlags::TYPE_64 | vk::QueryResultFlags::WAIT,
                )?;
            }
            if batch == 0 {
                continue;
            }
            for (&i, pair) in order.iter().zip(ticks.chunks_exact(2)) {
                let delta = pair[1].wrapping_sub(pair[0]) & self.tick_mask;
                samples[i].push(delta as f64 * self.gpu.timestamp_period_ns() * 1e-6);
            }
        }
        let mut medians = Vec::new();
        for (case, mut s) in cases.iter().zip(samples) {
            s.sort_by(f64::total_cmp);
            let n = s.len();
            let mid = (s[n / 2] + s[n / 2 - 1]) * 0.5;
            medians.push(mid);
            println!(
                "{label} {} n={n} median_ms={mid:.5} p99_ms={:.5}",
                case.name,
                s[(n * 99).div_ceil(100) - 1]
            );
        }
        Ok(medians)
    }
}

impl Drop for Bench<'_> {
    fn drop(&mut self) {
        let d = &self.gpu.device;
        unsafe {
            for (_, p) in self.pipelines.drain() {
                d.destroy_pipeline(p, None);
            }
            d.destroy_query_pool(self.queries, None);
            d.destroy_pipeline_layout(self.layout, None);
            d.destroy_descriptor_pool(self.pool, None);
            d.destroy_descriptor_set_layout(self.set_layout, None);
        }
        for buf in self.buffers.drain(..).chain(self.readback.take()) {
            self.gpu.destroy_buffer(buf);
        }
    }
}
