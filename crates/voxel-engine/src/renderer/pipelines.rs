//! Compile independent terrain programs in parallel during initialization.
//! The same list controls construction and destruction, including cleanup
//! after a partial driver failure.
use super::{Gpu, Result, RESOLVE_GROUP};
use crate::shaders;
use ash::vk;
use rayon::prelude::*;

#[derive(Default)]
pub(super) struct Pipelines {
    pub pyr: vk::Pipeline,
    pub beam: vk::Pipeline,
    pub cloud: vk::Pipeline,
    pub schedule: vk::Pipeline,
    pub holes: vk::Pipeline,
    pub hold: vk::Pipeline,
    pub trace: vk::Pipeline,
    pub trace_stats: vk::Pipeline,
    /// Trace the tiles whose rays can reach swaying voxels.
    pub trace_sway: vk::Pipeline,
    pub light: vk::Pipeline,
    pub mirror_list: vk::Pipeline,
    pub sheet: vk::Pipeline,
    pub mirror: vk::Pipeline,
    pub shade: vk::Pipeline,
    pub resolve: [vk::Pipeline; 4],
    pub resolve_body: [vk::Pipeline; 4],
}

type Job<'a> = (&'a mut vk::Pipeline, &'static [u8], (u32, u32), i32);

impl Pipelines {
    fn jobs(&mut self) -> Vec<Job<'_>> {
        let mut jobs: Vec<Job<'_>> = vec![
            (&mut self.pyr, shaders::DEPTHPYR, (8, 8), -1),
            (&mut self.beam, shaders::BEAM, (64, 1), -1),
            (&mut self.cloud, shaders::CLOUD, (8, 8), -1),
            (&mut self.schedule, shaders::SCHEDULE, (128, 1), -1),
            (&mut self.holes, shaders::HOLES, (64, 1), -1),
            (&mut self.hold, shaders::HOLD, (16, 8), -1),
            (&mut self.trace, shaders::TRACE, (64, 1), -1),
            (&mut self.trace_stats, shaders::TRACE_STATS, (64, 1), -1),
            (&mut self.trace_sway, shaders::TRACE_SWAY, (64, 1), -1),
            (&mut self.light, shaders::LIGHT, (64, 1), -1),
            (&mut self.mirror_list, shaders::MIRROR_LIST, (16, 8), -1),
            (&mut self.sheet, shaders::SHEET, (16, 8), -1),
            (&mut self.mirror, shaders::MIRROR, (64, 1), -1),
            (&mut self.shade, shaders::SHADE, (16, 8), -1),
        ];
        // Full and half share one uniform pipeline. Prepare all adaptive
        // rates up front, for both ordinary and moving body reflections.
        for (set, spv) in [
            (&mut self.resolve, shaders::RESOLVE),
            (&mut self.resolve_body, shaders::RESOLVE_BODIES),
        ] {
            for (target, mode) in set.iter_mut().zip([-1, 2, 3, 4]) {
                jobs.push((target, spv, RESOLVE_GROUP, mode));
            }
        }
        jobs
    }

    pub(super) fn new(
        gpu: &Gpu,
        pipeline_layout: vk::PipelineLayout,
        material_pairs: bool,
        tile_stride: u32,
    ) -> Result<Self> {
        let mut programs = Self::default();
        let result =
            programs
                .jobs()
                .into_par_iter()
                .try_for_each(|(target, spv, wg, mode)| -> Result<()> {
                    unsafe {
                        let module = gpu.create_shader_module(spv)?;
                        let entry = c"main";
                        let spec_data = [
                            wg.0,
                            wg.1,
                            u32::from(material_pairs),
                            tile_stride,
                            mode as u32,
                        ];
                        let spec_entries = [
                            vk::SpecializationMapEntry::default()
                                .constant_id(0)
                                .offset(0)
                                .size(4),
                            vk::SpecializationMapEntry::default()
                                .constant_id(1)
                                .offset(4)
                                .size(4),
                            vk::SpecializationMapEntry::default()
                                .constant_id(7)
                                .offset(8)
                                .size(4),
                            vk::SpecializationMapEntry::default()
                                .constant_id(8)
                                .offset(12)
                                .size(4),
                            vk::SpecializationMapEntry::default()
                                .constant_id(9)
                                .offset(16)
                                .size(4),
                        ];
                        let spec_info = vk::SpecializationInfo::default()
                            .map_entries(&spec_entries)
                            .data(bytemuck::cast_slice(&spec_data));
                        let stage = vk::PipelineShaderStageCreateInfo::default()
                            .stage(vk::ShaderStageFlags::COMPUTE)
                            .module(module)
                            .name(entry)
                            .specialization_info(&spec_info);
                        let p = gpu.device.create_compute_pipelines(
                            gpu.pipeline_cache(),
                            &[vk::ComputePipelineCreateInfo::default()
                                .stage(stage)
                                .layout(pipeline_layout)],
                            None,
                        );
                        gpu.device.destroy_shader_module(module, None);
                        *target = p.map_err(|(_, e)| e)?[0];
                    }
                    Ok(())
                });
        if let Err(err) = result {
            programs.destroy(gpu);
            return Err(err);
        }
        Ok(programs)
    }
    pub(super) fn destroy(mut self, gpu: &Gpu) {
        for (target, ..) in self.jobs() {
            unsafe {
                gpu.device.destroy_pipeline(*target, None);
            }
        }
    }
}
