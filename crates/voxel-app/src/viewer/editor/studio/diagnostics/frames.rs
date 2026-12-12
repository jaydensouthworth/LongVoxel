//! The wall interval starts at acquisition of this frame and ends at
//! acquisition of the next. A GPU query belongs to the submitted draw
//! ID in its fence slot. Never attach it to the frame reading the slot.
use super::super::{Editor, Live};
use std::{collections::VecDeque, sync::atomic::Ordering::Relaxed};
use voxel_engine::renderer::PassTimes;
use voxel_scene::graphics::TraceRate;

const CAPACITY: usize = 2048;

#[derive(Default, Clone, Copy, Debug)]
pub(super) struct Gpu {
    pub ms: f32,
    pub stages: [f32; 8],
}

impl From<&PassTimes> for Gpu {
    fn from(t: &PassTimes) -> Self {
        Self {
            ms: (t.setup + t.total() + t.copy) as f32,
            stages: [
                t.setup + t.pyramid + t.beam + t.schedule,
                t.trace,
                t.light,
                t.shade,
                t.resolve,
                t.effects - t.hud,
                t.hud,
                t.copy,
            ]
            .map(|v| v.max(0.) as f32),
        }
    }
}

#[derive(Default, Clone, Copy)]
pub(super) struct Frame {
    pub id: u64,
    pub wall: f32,
    pub cpu: [f32; 6],
    pub gpu: Option<Gpu>,
    pub rate: &'static str,
    pub pixels: [u32; 2],
    pub window: [u32; 2],
    pub present: &'static str,
    pub validation: bool,
    pub pending: usize,
    pub queued: usize,
    pub nodes: usize,
    pub bytes: usize,
    pub detailed: usize,
    pub distant: usize,
    pub culled: usize,
    pub tick: u64,
    pub lag: u64,
    pub paths: usize,
}

#[derive(Default)]
pub(in crate::viewer::editor::studio) struct History {
    frames: VecDeque<Frame>,
    play: bool,
    gap: bool,
}

impl History {
    pub(super) fn clear(&mut self) {
        self.frames.clear();
    }
    fn start(&mut self, frame: Frame, dt: f32, play: bool, paused: bool) {
        if play != self.play {
            self.play = play;
            self.clear();
        }
        if let Some(prev) = self.frames.back_mut() {
            if !paused
                && !self.gap
                && prev.id.checked_add(1) == Some(frame.id)
                && dt.is_finite()
                && dt > 0.
            {
                prev.wall = dt * 1e3;
            }
        }
        self.gap = paused;
        // Keep the Play sample available while reviewing a paused game.
        if paused {
            return;
        }
        if self.frames.len() == CAPACITY {
            self.frames.pop_front();
        }
        self.frames.push_back(frame);
    }
    fn complete(&mut self, id: u64, gpu: Gpu) {
        // Usually one or two entries. No linear search over the window
        // after a pause, surface rebuild or history reset.
        let Some(last) = self.frames.back() else {
            return;
        };
        let Some(distance) = last.id.checked_sub(id) else {
            return;
        };
        let Some(index) = (self.frames.len() - 1).checked_sub(distance as usize) else {
            return;
        };
        let row = &mut self.frames[index];
        if row.id == id {
            row.gpu = Some(gpu);
        }
    }
}

impl Editor {
    pub(in crate::viewer) fn profile_gpu(&mut self, id: u64, t: &PassTimes) {
        self.studio.state.history.complete(id, t.into());
    }
    pub(in crate::viewer) fn profile_frame(
        &mut self,
        id: u64,
        dt: f32,
        cpu: [f32; 6],
        pixels: [u32; 2],
        window: [u32; 2],
        present: &'static str,
        validation: bool,
        rate: TraceRate,
        live: &Live,
    ) {
        let s = &mut self.studio.state;
        let st = live.streamer().stats();
        let f = &live.animation.formations;
        let counts = f.frame.counts();
        let (tick, lag) = f.progress();
        let frame = Frame {
            id,
            cpu,
            pixels,
            window,
            present,
            validation,
            rate: match rate {
                TraceRate::Full => "1:1",
                TraceRate::Half => "1:2",
                TraceRate::Quarter => "1:4",
                TraceRate::Eighth => "1:8",
                TraceRate::Sixteenth => "1:16",
                TraceRate::Adaptive => "auto",
            },
            pending: st.pending.load(Relaxed),
            queued: st.queued_bytes.load(Relaxed),
            nodes: st.nodes_used.load(Relaxed),
            bytes: st.mats_used.load(Relaxed),
            detailed: counts.geometry,
            distant: counts.distant,
            culled: counts.culled,
            tick,
            lag,
            paths: f.status.pending,
            ..Default::default()
        };
        s.history
            .start(frame, dt, s.playing.is_some(), s.playing == Some(true));
    }
}

#[derive(Default, Clone, Copy, Debug)]
pub(super) struct Stats {
    pub mean: f32,
    pub low: f32,
    pub p99: f32,
    pub gpu_p99: Option<f32>,
    pub slow: usize,
}

#[derive(Default)]
pub(super) struct Capture {
    pub rows: Vec<Frame>,
    pub play: bool,
    pub frozen: bool,
    pub cpu: bool,
    pub stats: Stats,
    pub index: usize,
    scratch: Vec<f32>,
}

fn p99(values: &mut [f32]) -> Option<f32> {
    let i = values.len() * 99 / 100;
    (!values.is_empty()).then(|| *values.select_nth_unstable_by(i, f32::total_cmp).1)
}

impl Capture {
    pub fn refresh(&mut self, h: &History) {
        if self.frozen {
            return;
        }
        self.rows.clear();
        self.rows.extend(h.frames.iter().filter(|f| f.wall > 0.));
        self.index = self
            .rows
            .iter()
            .rposition(|f| f.gpu.is_some())
            .unwrap_or_else(|| self.rows.len().saturating_sub(1));
        self.play = h.play;
        self.scratch.clear();
        self.scratch.extend(self.rows.iter().map(|r| r.wall));
        let sum: f64 = self.scratch.iter().map(|&x| f64::from(x)).sum();
        let Some(wall) = p99(&mut self.scratch) else {
            self.stats = Stats::default();
            return;
        };
        self.scratch.clear();
        self.scratch
            .extend(self.rows.iter().filter_map(|r| r.gpu.map(|g| g.ms)));
        self.stats = Stats {
            mean: (1e3 * self.rows.len() as f64 / sum) as f32,
            low: 1e3 / wall,
            p99: wall,
            gpu_p99: p99(&mut self.scratch),
            slow: self.rows.iter().filter(|r| r.wall > 4.).count(),
        };
    }

    pub fn select(&mut self, index: usize) {
        if !self.rows.is_empty() {
            self.frozen = true;
            self.index = index.min(self.rows.len() - 1);
        }
    }

    pub fn slowest(&mut self) {
        if let Some((i, _)) = self
            .rows
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.wall.total_cmp(&b.1.wall))
        {
            self.select(i);
        }
    }

    pub fn csv(&self) -> String {
        use std::fmt::Write;
        let mut out=String::from("draw,view,width,height,trace_rate,wall_ms,wait_ms,prepare_ms,record_ms,pace_ms,submit_ms,present_ms,gpu_ms,setup_schedule_ms,trace_ms,light_ms,shade_ms,resolve_ms,effects_ms,hud_ms,copy_ms,pending,queued_bytes,nodes,material_bytes,detailed,distant,culled,tick,lag_ticks,orders,window_width,window_height,presentation,validation\n");
        let mode = if self.play { "game" } else { "scene" };
        for r in &self.rows {
            let _ = write!(
                out,
                "{},{mode},{},{},{},{:.4}",
                r.id, r.pixels[0], r.pixels[1], r.rate, r.wall
            );
            for v in r.cpu {
                let _ = write!(out, ",{v:.4}");
            }
            if let Some(g) = r.gpu {
                let _ = write!(out, ",{:.4}", g.ms);
                for v in g.stages {
                    let _ = write!(out, ",{v:.4}");
                }
            } else {
                out.push_str(",,,,,,,,,");
            }
            let _ = writeln!(
                out,
                ",{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
                r.pending,
                r.queued,
                r.nodes,
                r.bytes,
                r.detailed,
                r.distant,
                r.culled,
                r.tick,
                r.lag,
                r.paths,
                r.window[0],
                r.window[1],
                r.present,
                r.validation
            );
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn frame(id: u64) -> Frame {
        Frame {
            id,
            pixels: [811, 663],
            window: [1439, 960],
            present: "Mailbox",
            validation: true,
            ..Default::default()
        }
    }
    fn gpu(ms: f32) -> Gpu {
        Gpu {
            ms,
            ..Default::default()
        }
    }
    #[test]
    fn wall_and_delayed_gpu_belong_to_the_original_draw_and_pause_does_not_pollute_play() {
        let mut h = History::default();
        let mut c = Capture::default();
        // floor(0.99 * 101) is element 99, one below the maximum.
        for i in 0..=101 {
            h.start(
                frame(i),
                if i == 51 {
                    0.009
                } else if i == 17 {
                    0.005
                } else {
                    0.003
                },
                false,
                false,
            );
            if i >= 2 {
                h.complete(i - 2, gpu((i - 2) as f32));
            }
        }
        c.refresh(&h);
        assert_eq!(c.rows.len(), 101);
        assert_eq!(c.stats.p99, 5.);
        assert_eq!(c.stats.low, 200.);
        assert_eq!(c.stats.slow, 2);
        assert_eq!(c.stats.gpu_p99, Some(99.));
        assert!(c.rows[100].gpu.is_none());
        c.slowest();
        assert_eq!(c.rows[c.index].id, 50);
        assert_eq!(c.rows[c.index].gpu.unwrap().ms, 50.);
        h.start(frame(102), 1., true, false);
        h.complete(100, gpu(100.));
        h.start(frame(103), 0.002, true, false);
        h.start(frame(104), 0.00001, true, true);
        h.start(frame(190), 1., true, false);
        h.start(frame(191), 0.003, true, false);
        c.refresh(&h);
        assert_eq!(c.rows.len(), 101);
        c.frozen = false;
        c.refresh(&h);
        assert_eq!(c.rows.len(), 2);
        assert!(c.play && c.rows[0].gpu.is_none());
        assert_eq!(c.rows[0].wall, 2.);
        assert_eq!(c.rows[1].wall, 3.);
        h.complete(190, gpu(1.));
        c.refresh(&h);
        let csv = c.csv();
        assert!(csv.lines().all(|l| l.split(',').count() == 35));
        assert!(csv.lines().last().unwrap().contains(",1.0000,"));
        assert!(csv
            .lines()
            .last()
            .unwrap()
            .ends_with(",1439,960,Mailbox,true"));
    }
}
