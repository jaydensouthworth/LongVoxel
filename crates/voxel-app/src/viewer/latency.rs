//! Wall, presentation and GPU times carry explicit frame identities because
//! a loop iteration submits one frame, presents another and reads an older one.
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;

pub(super) struct LatencySample {
    pub clock_index: usize,
    pub draw: u64,
    pub presented: Option<u64>,
    pub wait_ms: Option<f32>,
    pub present_ms: Option<f32>,
    pub gap_ms: f32,
    pub submit_ms: f32,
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
    writeln!(out, "draw,clock,interval_ms,presented,wait_ms,present_ms,gap_ms,submit_ms,gpu_frame,gpu_setup_ms,gpu_passes_ms,gpu_copy_ms")?;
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
                writeln!(out, "{frame},{setup:.4},{passes:.4},{copy:.4}")?
            }
            None => writeln!(out, ",,,")?,
        }
    }
    out.flush()
}
