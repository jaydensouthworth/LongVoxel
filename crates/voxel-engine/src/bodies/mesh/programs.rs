//! Pipeline lifetimes follow the device and descriptor layout. Replacing
//! geometry or removing the last actor does not invalidate the programs.
//! A background build never touches command buffers, descriptors, device
//! allocations owned by the renderer, or an in-flight frame.
use super::{BodyRenderer, Gpu, LightingPipelines, Program, Surfaces};
use crate::gpu::Compiler;
use anyhow::{anyhow, Result};
use ash::vk;
use rayon::prelude::*;
use std::{
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::Instant,
};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Target {
    layout: vk::PipelineLayout,
    color: vk::Format,
    depth: vk::Format,
}

#[derive(Default)]
pub(in crate::bodies) struct Compiled {
    pub(super) surface: Surfaces,
    pub(super) depth: vk::Pipeline,
    pub(super) refit: vk::Pipeline,
    pub(in crate::bodies) shade: LightingPipelines,
}

#[derive(Clone, Copy)]
enum Shader {
    Lit(Program, bool),
    Surface(Program),
    Shade(bool),
    Refit,
}

impl Target {
    fn compile(self, gpu: &Compiler, job: Shader) -> Result<vk::Pipeline> {
        let Self {
            layout,
            color,
            depth,
        } = self;
        let entries = [vk::SpecializationMapEntry::default().constant_id(2).size(4)];
        let lamps = matches!(job, Shader::Lit(_, true) | Shader::Shade(true));
        let data = u32::from(lamps).to_ne_bytes();
        let spec = vk::SpecializationInfo::default()
            .map_entries(&entries)
            .data(&data);
        match job {
            Shader::Lit(program, _) => {
                BodyRenderer::surface(gpu, layout, color, depth, program, Some((&spec, lamps)))
            }
            Shader::Surface(program) => {
                BodyRenderer::surface(gpu, layout, color, depth, program, None)
            }
            Shader::Shade(_) => {
                let code = if gpu.triangle_queries {
                    crate::shaders::SHADE_QUERY
                } else {
                    crate::shaders::SHADE_MESHES
                };
                BodyRenderer::compute(gpu, layout, code, Some(&spec))
            }
            Shader::Refit => BodyRenderer::compute(gpu, layout, crate::shaders::MESH_REFIT, None),
        }
    }

    fn build(self, gpu: &Compiler) -> Result<Compiled> {
        use Program::*;
        use Shader::*;
        let now = Instant::now();
        let mut result = Compiled::default();
        let [actor, actor_lit] = &mut result.surface.character.0;
        let [early, early_lit] = &mut result.surface.early.0;
        let [receiver, receiver_lit] = &mut result.surface.voxels.0;
        let [shade, shade_lit] = &mut result.shade.0;
        let jobs = [
            (actor, Lit(Mesh, false)),
            (actor_lit, Lit(Mesh, true)),
            (early, Lit(MeshEarly, false)),
            (early_lit, Lit(MeshEarly, true)),
            (receiver, Lit(MeshReceiver, false)),
            (receiver_lit, Lit(MeshReceiver, true)),
            (shade, Shade(false)),
            (shade_lit, Shade(true)),
            (&mut result.surface.ground, Surface(Ground)),
            (&mut result.depth, Surface(MeshSun)),
            (&mut result.refit, Refit),
        ];
        if let Err(e) = jobs
            .into_par_iter()
            .try_for_each(|(slot, job)| -> Result<()> {
                *slot = self.compile(gpu, job)?;
                Ok(())
            })
        {
            result.destroy(&gpu.device);
            return Err(e);
        }
        log::info!(
            "mesh pipelines ready in {:.1} ms",
            now.elapsed().as_secs_f64() * 1000.
        );
        Ok(result)
    }
}

impl Compiled {
    // Only MeshPrograms retires handles. MeshDraw borrows via Arc while
    // active. It is discarded before release, with the device idle.
    fn destroy(&self, d: &ash::Device) {
        let s = &self.surface;
        let lit = [&s.character, &s.early, &s.voxels, &self.shade];
        for p in lit
            .into_iter()
            .flat_map(|p| p.0)
            .chain([s.ground, self.depth, self.refit])
        {
            unsafe { d.destroy_pipeline(p, None) };
        }
    }
}

enum Entry {
    Working(JoinHandle<Result<Compiled>>),
    Ready(Arc<Compiled>),
}

impl Entry {
    fn resolve(self) -> Result<Arc<Compiled>> {
        match self {
            Self::Ready(p) => Ok(p),
            Self::Working(job) => job
                .join()
                .map_err(|_| anyhow!("mesh shader task panicked"))?
                .map(Arc::new),
        }
    }
}

#[derive(Default)]
pub(crate) struct MeshPrograms(Mutex<Vec<(Target, Entry)>>);

impl MeshPrograms {
    fn entries(&self) -> std::sync::MutexGuard<'_, Vec<(Target, Entry)>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn prepare(&self, gpu: &Gpu, target: Target) -> Result<bool> {
        let mut entries = self.entries();
        if let Some((_, entry)) = entries.iter().find(|(key, _)| *key == target) {
            return Ok(match entry {
                Entry::Ready(_) => true,
                Entry::Working(t) => t.is_finished(),
            });
        }
        // The Vulkan cache was created without EXTERNALLY_SYNCHRONIZED.
        // Keep outstanding tasks in Gpu so even a dropped renderer cannot
        // leave one running during cache serialization or vkDestroyDevice.
        let compiler = gpu.compiler();
        let job = thread::Builder::new()
            .name("mesh-compilation".into())
            .spawn(move || {
                crate::stream::background_priority();
                let n = thread::available_parallelism()
                    .map_or(1, usize::from)
                    .min(3);
                let pool = rayon::ThreadPoolBuilder::new()
                    .num_threads(n)
                    .thread_name(|i| format!("mesh-shader-{i}"))
                    .start_handler(|_| crate::stream::background_priority())
                    .build()?;
                pool.install(|| target.build(&compiler))
            })?;
        entries.push((target, Entry::Working(job)));
        Ok(false)
    }

    pub(super) fn get(
        &self,
        gpu: &Gpu,
        layout: vk::PipelineLayout,
        color: vk::Format,
        depth: vk::Format,
    ) -> Result<Arc<Compiled>> {
        let target = Target {
            layout,
            color,
            depth,
        };
        let mut entries = self.entries();
        let programs = if let Some(i) = entries.iter().position(|(k, _)| *k == target) {
            if let Entry::Ready(p) = &entries[i].1 {
                return Ok(p.clone());
            }
            entries.swap_remove(i).1.resolve()?
        } else {
            Arc::new(target.build(&gpu.compiler())?)
        };
        entries.push((target, Entry::Ready(programs.clone())));
        Ok(programs)
    }

    pub(in crate::bodies) fn release(&self, device: &ash::Device, layout: vk::PipelineLayout) {
        let mut entries = self.entries();
        for index in (0..entries.len()).rev() {
            if entries[index].0.layout == layout {
                if let Ok(p) = entries.swap_remove(index).1.resolve() {
                    p.destroy(device);
                }
            }
        }
    }

    pub(crate) fn destroy(&mut self, device: &ash::Device) {
        for (_, task) in self.entries().drain(..) {
            if let Ok(p) = task.resolve() {
                p.destroy(device);
            }
        }
    }
}

impl BodyRenderer {
    /// Request the mesh programs for this surface without blocking input.
    /// Returns false while building. The next set_meshes consumes the result
    /// (including any driver error). A synchronous load may skip this call.
    pub fn prepare_meshes(&self, gpu: &Gpu) -> Result<bool> {
        gpu.mesh_programs.prepare(
            gpu,
            Target {
                layout: self.layout,
                color: self.format,
                depth: self.depth.format,
            },
        )
    }
}
