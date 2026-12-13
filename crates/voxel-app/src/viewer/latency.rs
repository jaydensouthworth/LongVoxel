//! Wall, presentation and GPU times carry explicit frame identities because
//! a loop iteration submits one frame, presents another and reads an older one.
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;

/// Mean, p99 and p99.9 of a nonempty span. Preserve the original frame
/// order for diagnostics. Only the last 1% needs a second selection.
pub(super) fn report(samples: &[f32], scratch: &mut Vec<f32>) -> (f32, f32, f32) {
    let n = samples.len();
    let avg = (samples.iter().map(|&dt| f64::from(dt)).sum::<f64>() / n as f64) as f32;
    scratch.clear();
    scratch.extend_from_slice(samples);
    let (i, j) = (n * 99 / 100, n * 999 / 1000);
    let (_, low, tail) = scratch.select_nth_unstable_by(i, f32::total_cmp);
    let slow = if i == j {
        *low
    } else {
        *tail.select_nth_unstable_by(j - i - 1, f32::total_cmp).1
    };
    (avg, *low, slow)
}

/// After `report` the upper percentile is partitioned, including the
/// boundary element. Reuse that slice without a sort or allocation.
pub(super) fn tail_mean(partitioned: &[f32]) -> f64 {
    let tail = &partitioned[partitioned.len() * 99 / 100..];
    tail.iter().map(|&x| f64::from(x)).sum::<f64>() / tail.len() as f64
}

pub(super) struct LatencySample {
    pub clock_index: usize,
    pub draw: u64,
    pub presented: Option<u64>,
    pub wait_ms: Option<f32>,
    pub present_ms: Option<f32>,
    pub gap_ms: f32,
    pub submit_ms: f32,
    pub post_submit_ms: f32,
    /// Counts for draw, not presented or gpu_frame.
    pub crowd: voxel_engine::crowd::Counts,
    pub triangles: usize,
    pub posed_parts: usize,
    /// Submitted frame ID, GPU setup, passes and output copy in milliseconds.
    pub gpu: Option<(u64, f64, f64, f64)>,
}

pub(super) fn write<'a>(
    path: &Path,
    samples: impl Iterator<Item = &'a LatencySample>,
    clocks: &[f64],
    dts: &[f32],
) -> io::Result<()> {
    let mut out = BufWriter::new(File::create(path)?);
    writeln!(out, "draw,clock,interval_ms,presented,wait_ms,present_ms,gap_ms,submit_ms,gpu_frame,gpu_setup_ms,gpu_passes_ms,gpu_copy_ms,post_submit_ms,crowd_mesh,crowd_atlas,crowd_culled,crowd_triangles,posed_parts")?;
    for s in samples {
        let i = s.clock_index;
        write!(out, "{},{:.6},{:.4},", s.draw, clocks[i], dts[i] * 1e3)?;
        if let Some(frame) = s.presented {
            write!(out, "{frame}")?;
        }
        write!(out, ",")?;
        if let Some(ms) = s.wait_ms {
            write!(out, "{ms:.4}")?;
        }
        write!(out, ",")?;
        if let Some(ms) = s.present_ms {
            write!(out, "{ms:.4}")?;
        }
        write!(out, ",{:.4},{:.4},", s.gap_ms, s.submit_ms)?;
        match s.gpu {
            Some((frame, setup, passes, copy)) => {
                write!(out, "{frame},{setup:.4},{passes:.4},{copy:.4}")?
            }
            None => write!(out, ",,,")?,
        }
        writeln!(
            out, ",{:.4},{},{},{},{},{}", s.post_submit_ms,
            s.crowd.geometry, s.crowd.distant, s.crowd.culled, s.triangles, s.posed_parts
        )?;
    }
    out.flush()
}

#[test]
fn running_and_final_reports_match_sorted_frames() {
    let mut scratch = Vec::new();
    for n in [20000, 1, 99, 100, 101, 211, 999, 1000, 1001, 1800, 11057] {
        let mut samples: Vec<_> = (0..n).map(|i| (i * 91 % 307) as f32).collect();
        let (avg, p99, p999) = report(&samples, &mut scratch);
        assert_eq!(avg, samples.iter().sum::<f32>() / n as f32);
        samples.sort_unstable_by(f32::total_cmp);
        assert_eq!(p99, samples[n * 99 / 100]);
        assert_eq!(p999, samples[n * 999 / 1000]);
        assert_eq!(tail_mean(&scratch), tail_mean(&samples));
    }
}
