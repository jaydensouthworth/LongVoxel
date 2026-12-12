//! Height-grid operations for terrain and continuous scalar fields.
use anyhow::{ensure, Result};
use rayon::prelude::*;

fn check(dims: [usize; 2], samples: &[f32]) -> Result<()> {
    let [w, h] = dims;
    ensure!(
        w > 0 && h > 0 && w.checked_mul(h) == Some(samples.len()),
        "grid dimensions do not match data"
    );
    ensure!(
        samples.iter().all(|v| v.is_finite()),
        "non-finite grid value"
    );
    Ok(())
}

/// Greatest surface below the original heights with every eight-way
/// grade at or under the given rise per cell. The two sweeps compute
/// the lower envelope of cones in the octile metric. Accounts for
/// material on valley walls falling below an angle of repose after a cut.
pub fn limit_grade(dims: [usize; 2], samples: &mut [f32], rise: f32) -> Result<()> {
    check(dims, samples)?;
    ensure!(rise >= 0. && rise.is_finite(), "invalid rise");
    let [w, h] = dims;
    let diag = std::f32::consts::SQRT_2 * rise;
    for z in 0..h {
        for x in 0..w {
            let i = z * w + x;
            let mut v = samples[i];
            if x > 0 {
                v = v.min(samples[i - 1] + rise);
            }
            if z > 0 {
                v = v.min(samples[i - w] + rise);
                if x > 0 {
                    v = v.min(samples[i - w - 1] + diag);
                }
                if x + 1 < w {
                    v = v.min(samples[i - w + 1] + diag);
                }
            }
            samples[i] = v;
        }
    }
    for z in (0..h).rev() {
        for x in (0..w).rev() {
            let i = z * w + x;
            let mut v = samples[i];
            if x + 1 < w {
                v = v.min(samples[i + 1] + rise);
            }
            if z + 1 < h {
                v = v.min(samples[i + w] + rise);
                if x + 1 < w {
                    v = v.min(samples[i + w + 1] + diag);
                }
                if x > 0 {
                    v = v.min(samples[i + w - 1] + diag);
                }
            }
            samples[i] = v;
        }
    }
    Ok(())
}

/// Separable mean over a cropped rectangular window. O(w*h), including
/// for bounded radii. Accumulate in f64 to avoid drift on long scan lines.
pub fn smooth(dims: [usize; 2], samples: &mut [f32], radius: [usize; 2]) -> Result<()> {
    check(dims, samples)?;
    let [w, h] = dims;
    let mut sums = vec![0f64; samples.len()];
    let (rx, ry) = (radius[0].min(w - 1), radius[1].min(h - 1));
    sums.par_chunks_exact_mut(w)
        .zip(samples.par_chunks_exact(w))
        .for_each(|(dest, src)| {
            let mut value = src[..rx].iter().map(|&x| x as f64).sum::<f64>();
            for x in 0..w {
                if x + rx < w {
                    value += src[x + rx] as f64;
                }
                if x > rx {
                    value -= src[x - rx - 1] as f64;
                }
                dest[x] = value;
            }
        });
    let width: Vec<usize> = (0..w)
        .map(|x| (x + rx + 1).min(w) - x.saturating_sub(rx))
        .collect();
    let mut scan = vec![0f64; w];
    for row in sums[..ry * w].chunks_exact(w) {
        for (s, &v) in scan.iter_mut().zip(row) {
            *s += v;
        }
    }
    for (z, dest) in samples.chunks_exact_mut(w).enumerate() {
        if z + ry < h {
            for (s, &v) in scan.iter_mut().zip(&sums[(z + ry) * w..]) {
                *s += v;
            }
        }
        if z > ry {
            for (s, &v) in scan.iter_mut().zip(&sums[(z - ry - 1) * w..]) {
                *s -= v;
            }
        }
        let rows = (z + ry + 1).min(h) - z.saturating_sub(ry);
        for x in 0..w {
            dest[x] = (scan[x] / (width[x] * rows) as f64) as f32;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn erosion_follows_the_deepest_cut_in_all_octants() -> Result<()> {
        let (w, h) = (23, 17);
        let mut grid = vec![999.; w * h];
        let cuts = [(3, 4, 7.), (13, 4, -1.), (16, 14, -2.), (8, 16, 1.)];
        for &(x, z, y) in &cuts {
            grid[z * w + x] = y;
        }
        limit_grade([w, h], &mut grid, 2.)?;
        for z in 0..h {
            for x in 0..w {
                let expected = cuts
                    .iter()
                    .map(|&(a, b, y)| {
                        let (u, v) = (x.abs_diff(a), z.abs_diff(b));
                        y + 2. * (u.abs_diff(v) as f32 + u.min(v) as f32 * std::f32::consts::SQRT_2)
                    })
                    .fold(f32::INFINITY, f32::min);
                assert!((grid[z * w + x] - expected).abs() < 1e-4);
            }
        }
        Ok(())
    }

    #[test]
    fn mean_matches_direct_sum_including_partial_edges() -> Result<()> {
        let (w, h) = (79, 33);
        let data: Vec<_> = (0..w * h).map(|i| ((i * 37) % 113) as f32).collect();
        for r in [[0, 0], [7, 3], [999, 1], [40, usize::MAX]] {
            let mut result = data.clone();
            smooth([w, h], &mut result, r)?;
            for z in 0..h {
                for x in 0..w {
                    let mut sum = 0.;
                    let mut n = 0;
                    for j in z.saturating_sub(r[1])..=z.saturating_add(r[1]).min(h - 1) {
                        for i in x.saturating_sub(r[0])..=x.saturating_add(r[0]).min(w - 1) {
                            sum += data[j * w + i];
                            n += 1;
                        }
                    }
                    assert_eq!(result[z * w + x], sum / n as f32);
                }
            }
        }
        Ok(())
    }
}
