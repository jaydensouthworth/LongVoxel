//! Optional timings for the separate crowd passes. Measured alongside
//! the normal frame timestamps. Read a completed flight slot at upload
//! without a device wait. Timer boundaries can reduce GPU overlap, so
//! leave these off when reporting end-to-end frame times.
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
const MARKS: usize = 10;
pub(super) struct Profile {
    device: ash::Device,
    pool: vk::QueryPool,
    ready: [AtomicBool; 2],
    period: f64,
    samples: usize,
    accumulated: [f64; MARKS - 1],
}

impl Profile {
    pub(super) fn new(gpu: &Gpu) -> Option<Self> {
        if std::env::var_os("LV_CROWD_PROFILE").is_none() {
            return None;
        }
        let info = vk::QueryPoolCreateInfo::default()
            .query_type(vk::QueryType::TIMESTAMP)
            .query_count((2 * MARKS) as u32);
        let pool = unsafe { gpu.device.create_query_pool(&info, None) }.ok()?;
        Some(Self {
            device: gpu.device.clone(),
            pool,
            ready: Default::default(),
            period: gpu.timestamp_period_ns() / 1e6,
            samples: 0,
            accumulated: [0.; MARKS - 1],
        })
    }
    pub(super) fn geometry(&self,models:&[Resident],parity:usize) {
        if self.samples != 0 {return;}
        let mut info = String::new();
        for (i,m) in models.iter().enumerate() {
            use std::fmt::Write;
            let r=m.ranges[parity];
            let fine=(m.count - m.fine_start) as u64 * r.refined as u64 / 3;
            let ordinary=if m.fine_start==0 {m.count}else{m.fine_start};
            let plain=ordinary as u64 * u64::from(r.detail-r.assembled-r.fine[1])/3;
            let triangles=|list:&[Slice]| list.iter().map(|s|s.indices.len() as u64*u64::from(s.count)/3).sum::<u64>();
            let coarse = plain+triangles(&m.slices[parity][0])+u64::from(m.retained)*u64::from(r.distant)/3;
            let high = fine+triangles(&m.slices[parity][1]);
            let cast = (m.count-m.fine_start) as u64 * r.casts.iter().sum::<u32>() as u64 / 3
                + triangles(&m.casters[parity]);
            if coarse+high+cast>20000 {
                let _=write!(&mut info,"  {i}={}/{}/{}",coarse/1000,high/1000,cast/1000);
            }
        }
        log::info!("crowd triangles by model, k base/fine/cast ·{info}");
    }
    pub(super) fn collect(&mut self, slot: usize) {
        if !self.ready[slot].swap(false, Ordering::Relaxed) {
            return;
        }
        let mut times = [0u64; MARKS];
        let result = unsafe {
            self.device.get_query_pool_results(
                self.pool,
                (slot * MARKS) as u32,
                &mut times,
                vk::QueryResultFlags::TYPE_64,
            )
        };
        if result.is_err() {
            return;
        }
        for (sum, p) in self.accumulated.iter_mut().zip(times.windows(2)) {
            *sum += p[1].wrapping_sub(p[0]) as f64 * self.period;
        }
        self.samples += 1;
        if self.samples >= 100 {
            let ms = self.accumulated.map(|x| x / self.samples as f64);
            log::info!("crowd GPU ms · cast, prepass, opaque fine/base, masked fine/base, images, ground, resolve · {:.3?}",ms);
            self.accumulated.fill(0.);
            self.samples = 0;
        }
    }
    pub(super) fn mark(&self, cb: vk::CommandBuffer, slot: usize, id: usize) {
        let base = (slot * MARKS) as u32;
        unsafe {
            if id == 0 {
                self.device
                    .cmd_reset_query_pool(cb, self.pool, base, MARKS as u32);
            }
            self.device.cmd_write_timestamp2(
                cb,
                vk::PipelineStageFlags2::ALL_COMMANDS,
                self.pool,
                base + id as u32,
            );
        }
        if id + 1 == MARKS {
            self.ready[slot].store(true, Ordering::Relaxed);
        }
    }
    pub(super) fn destroy(self) {
        unsafe {
            self.device.destroy_query_pool(self.pool, None);
        }
    }
}

impl CrowdDraw {
    pub(in crate::bodies) fn mark(&self, cb: vk::CommandBuffer, parity: usize, id: usize) {
        if let Some(p) = &self.profile {
            p.mark(cb, parity, id);
        }
    }
}
