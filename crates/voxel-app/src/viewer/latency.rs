//! Wall, presentation and GPU times carry explicit frame identities because
//! a loop iteration submits one frame, presents another and reads an older one.
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;

/// Commit the diagnostic buffers up front without adding any samples.
/// Touch only one slot per 4 KiB (and the final slot for an unaligned
/// start). Copy types leave nothing to drop in the spare capacity.
pub(super) fn buffer<T: Copy + Default>(n: usize) -> Vec<T> {
    let mut items = Vec::<T>::with_capacity(n);
    let slots = &mut items.spare_capacity_mut()[..n];
    let stride = (4096 / std::mem::size_of::<T>().max(1)).max(1);
    for slot in slots.iter_mut().step_by(stride) {
        std::hint::black_box(slot).write(T::default());
    }
    if let Some(slot) = slots.last_mut() {
        std::hint::black_box(slot).write(T::default());
    }
    items
}

fn p99_index(len: usize) -> usize {
    len * 99 / 100
}

/// Mean, p99 and p99.9 of a nonempty span. Preserve the original frame
/// order for diagnostics. Only the last 1% needs a second selection.
pub(super) fn report(samples: &[f32], scratch: &mut Vec<f32>) -> (f32, f32, f32) {
    let n = samples.len();
    let avg = (samples.iter().map(|&dt| f64::from(dt)).sum::<f64>() / n as f64) as f32;
    scratch.clear();
    scratch.extend_from_slice(samples);
    let (i, j) = (p99_index(n), n * 999 / 1000);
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
    let tail = &partitioned[p99_index(partitioned.len())..];
    tail.iter().map(|&x| f64::from(x)).sum::<f64>() / tail.len() as f64
}

/// Mean CPU phases for all complete measured intervals and the slowest
/// one percent of them. Keep the raw rows in draw order for LV_DUMP_PHASES.
pub(super) fn phase_means(rows: &[[f32; 11]], skip: usize) -> Option<([f64; 11], [f64; 11])> {
    // The first measured interval can start in the final warmup draw.
    // Only the very first recorded row lacks a predecessor.
    let start = skip.max(1);
    if rows.len().saturating_sub(start) < 100 {
        return None;
    }
    let mut order: Vec<_> = (start..rows.len()).collect();
    let tail = p99_index(order.len());
    order.select_nth_unstable_by(tail, |&a, &b| rows[a][9].total_cmp(&rows[b][9]));
    let mean = |frames: &[usize]| {
        let mut sums = [0f64; 11];
        for &i in frames {
            // dt is sampled just after image acquisition. This interval
            // ends with the event loop, fence and acquire of draw i.
            // Preparation through post-submit, including upload bytes,
            // belongs to the draw immediately before it.
            for (k, sum) in sums.iter_mut().enumerate() {
                let draw = if matches!(k, 1 | 2 | 8 | 9) { i } else { i - 1 };
                *sum += f64::from(rows[draw][k]);
            }
        }
        sums.map(|sum| sum / frames.len() as f64)
    };
    Some((mean(&order), mean(&order[tail..])))
}

#[derive(Clone, Copy, Default)]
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
fn preallocated_records_begin_empty_and_preserve_every_sample() {
    for n in [0, 1, 4095, 4096, 12701, 20001] {
        let mut rows = buffer::<[usize; 20]>(n);
        assert!(rows.is_empty());
        let start = rows.as_ptr();
        for i in 0..n {
            rows.push([i; 20]);
        }
        assert_eq!(rows.as_ptr(), start);
        assert_eq!(rows.len(), n);
        assert!(rows.iter().enumerate().all(|(i, row)| *row == [i; 20]));
    }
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

#[test]
fn slow_acquire_is_charged_to_the_interval_it_ends() {
    let mut rows = vec![[0.; 11]; 102];
    // The first measured interval ends on draw 2. Make every field of
    // its two contributing draws distinct, including the upload count.
    rows[1] = [1., 102., 103., 4., 5., 6., 7., 8., 109., 110., 11.];
    rows[2] = [201., 2., 3., 204., 205., 206., 207., 208., 9., 10., 211.];
    rows[101][0] = 999.; // work after the last measured interval
    let (all, slow) = phase_means(&rows, 2).unwrap();
    assert_eq!(slow, [1., 2., 3., 4., 5., 6., 7., 8., 9., 10., 11.]);
    assert_eq!(all[0], 202. / 100.);
    assert_eq!(all[2], 3. / 100.);
    assert_eq!(all[6], 214. / 100.);
}

#[test]
fn cpu_tail_covers_the_same_intervals_as_the_frame_report() {
    for n in [100, 101, 199, 200, 201, 956] {
        let mut rows = vec![[0.; 11]; n + 1];
        rows[0][9] = 1e6; // no preceding draw for this interval
        for (i, row) in rows[1..].iter_mut().enumerate() {
            row[9] = i as f32;
        }
        let (all, slow) = phase_means(&rows, 0).unwrap();
        let dt: Vec<_> = rows[1..].iter().map(|p| p[9]).collect();
        let mut scratch = Vec::new();
        let (avg, ..) = report(&dt, &mut scratch);
        assert_eq!(all[9], f64::from(avg));
        assert_eq!(slow[9], tail_mean(&scratch));
        assert!(phase_means(&rows, rows.len()).is_none());
    }
}
