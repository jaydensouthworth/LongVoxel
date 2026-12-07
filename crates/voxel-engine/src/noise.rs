//! f64 gradient noise for planet-scale domains (f32 loses sub-meter phase
//! accuracy beyond ~100 km, so sources sample terrain in f64).

#[inline]
fn hash2(ix: i64, iz: i64, seed: u64) -> u64 {
    let mut h = seed ^ (ix as u64).wrapping_mul(0x9E3779B97F4A7C15);
    h ^= (iz as u64).wrapping_mul(0xC2B2AE3D27D4EB4F);
    h = (h ^ (h >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    h = (h ^ (h >> 27)).wrapping_mul(0x94D049BB133111EB);
    h ^ (h >> 31)
}

/// The corner gradients of the lattice cell a call landed in. Samples
/// taken close together - a tile of terrain heights - mostly land in the
/// same cell of every octave but the finest, and hashing its four corners
/// is more than half of a call: `grad2_at` keeps them from one call to
/// the next. What it returns does not depend on what the cell held.
#[derive(Clone, Copy)]
pub struct Cell {
    ix: i64,
    iz: i64,
    seed: u64,
    g: [u8; 4],
}

impl Cell {
    pub const NONE: Cell = Cell { ix: i64::MIN, iz: i64::MIN, seed: 0, g: [0; 4] };
}

/// 2D gradient noise, output in about [-1, 1].
pub fn grad2(x: f64, z: f64, seed: u64) -> f64 {
    grad2_at(x, z, seed, &mut Cell::NONE.clone())
}

/// `grad2`, with the cell it lands in kept in (or taken from) `cell`.
#[inline]
pub fn grad2_at(x: f64, z: f64, seed: u64, cell: &mut Cell) -> f64 {
    let x0 = x.floor();
    let z0 = z.floor();
    let (ix, iz) = (x0 as i64, z0 as i64);
    let (fx, fz) = (x - x0, z - z0);
    // quintic fade
    let u = fx * fx * fx * (fx * (fx * 6.0 - 15.0) + 10.0);
    let v = fz * fz * fz * (fz * (fz * 6.0 - 15.0) + 10.0);

    // The 8 gradient directions, taken from a table: which of them a
    // corner has is as good as random, and a branch on it is mispredicted
    // most of the time - four times a call.
    #[inline]
    fn g(h: u8, fx: f64, fz: f64) -> f64 {
        const R: f64 = std::f64::consts::SQRT_2;
        const GX: [f64; 8] = [1.0, 1.0, -1.0, -1.0, R, -R, 0.0, 0.0];
        const GZ: [f64; 8] = [1.0, -1.0, 1.0, -1.0, 0.0, 0.0, R, -R];
        GX[h as usize & 7] * fx + GZ[h as usize & 7] * fz
    }
    if cell.ix != ix || cell.iz != iz || cell.seed != seed {
        *cell = Cell {
            ix,
            iz,
            seed,
            g: [
                (hash2(ix, iz, seed) & 7) as u8,
                (hash2(ix + 1, iz, seed) & 7) as u8,
                (hash2(ix, iz + 1, seed) & 7) as u8,
                (hash2(ix + 1, iz + 1, seed) & 7) as u8,
            ],
        };
    }
    let n00 = g(cell.g[0], fx, fz);
    let n10 = g(cell.g[1], fx - 1.0, fz);
    let n01 = g(cell.g[2], fx, fz - 1.0);
    let n11 = g(cell.g[3], fx - 1.0, fz - 1.0);
    let nx0 = n00 + u * (n10 - n00);
    let nx1 = n01 + u * (n11 - n01);
    (nx0 + v * (nx1 - nx0)) * 0.7071
}

#[derive(Clone, Copy)]
pub struct Octave {
    pub freq: f64, // cycles per meter
    pub amp: f64,  // meters
}

/// fBm over explicit octaves; octaves with wavelength < 2*step are skipped
/// (they can't be resolved at the sampling step anyway).
/// Returns (value, skipped_amplitude) — callers add skipped_amplitude to
/// any conservative bound they compute.
pub fn fbm(x: f64, z: f64, seed: u64, octaves: &[Octave], step: f64) -> (f64, f64) {
    let mut cells = [Cell::NONE; 16];
    fbm_at(x, z, seed, octaves, step, &mut cells[..octaves.len()])
}

/// `fbm`, with a `Cell` kept for each octave.
pub fn fbm_at(
    x: f64,
    z: f64,
    seed: u64,
    octaves: &[Octave],
    step: f64,
    cells: &mut [Cell],
) -> (f64, f64) {
    let mut v = 0.0;
    let mut skipped = 0.0;
    for (i, o) in octaves.iter().enumerate() {
        if 1.0 / o.freq < 2.0 * step {
            skipped += o.amp;
            continue;
        }
        let octave_seed = seed.wrapping_add(i as u64 * 1013);
        v += o.amp * grad2_at(x * o.freq, z * o.freq, octave_seed, &mut cells[i]);
    }
    (v, skipped)
}

/// Ridged variant: each octave contributes amp * (1 - |noise|)  (sharp crests).
pub fn ridged(x: f64, z: f64, seed: u64, octaves: &[Octave], step: f64) -> (f64, f64) {
    let mut cells = [Cell::NONE; 16];
    ridged_at(x, z, seed, octaves, step, &mut cells[..octaves.len()])
}

/// `ridged`, with a `Cell` kept for each octave.
pub fn ridged_at(
    x: f64,
    z: f64,
    seed: u64,
    octaves: &[Octave],
    step: f64,
    cells: &mut [Cell],
) -> (f64, f64) {
    let mut v = 0.0;
    let mut skipped = 0.0;
    let mut weight = 1.0;
    for (i, o) in octaves.iter().enumerate() {
        if 1.0 / o.freq < 2.0 * step {
            skipped += o.amp * weight;
            continue;
        }
        let octave_seed = seed.wrapping_add(i as u64 * 2027);
        let n = grad2_at(x * o.freq, z * o.freq, octave_seed, &mut cells[i]);
        let r = 1.0 - n.abs();
        let r = r * r;
        v += o.amp * r * weight;
        weight = (r * 0.9).clamp(0.0, 1.0); // crest-weighted cascade
    }
    (v, skipped)
}

/// Max |d value| over a horizontal distance `d` for a set of octaves:
/// each octave's slope is bounded by ~ 2π·freq·amp (grad2 |grad| ≲ 1.2).
pub fn variation_bound(octaves: &[Octave], d: f64) -> f64 {
    let mut b = 0.0;
    for o in octaves {
        b += o.amp * (2.6 * o.freq * d).min(2.0);
    }
    b
}

pub fn make_octaves(base_wavelength_m: f64, base_amp_m: f64, n: usize, lacunarity: f64, gain: f64) -> Vec<Octave> {
    let mut v = Vec::with_capacity(n);
    let mut freq = 1.0 / base_wavelength_m;
    let mut amp = base_amp_m;
    for _ in 0..n {
        v.push(Octave { freq, amp });
        freq *= lacunarity;
        amp *= gain;
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The gradient as it was first written, a branch for each direction.
    fn g_ref(h: u64, fx: f64, fz: f64) -> f64 {
        match h & 7 {
            0 => fx + fz,
            1 => fx - fz,
            2 => -fx + fz,
            3 => -fx - fz,
            4 => std::f64::consts::SQRT_2 * fx,
            5 => -std::f64::consts::SQRT_2 * fx,
            6 => std::f64::consts::SQRT_2 * fz,
            _ => -std::f64::consts::SQRT_2 * fz,
        }
    }

    fn grad2_ref(x: f64, z: f64, seed: u64) -> f64 {
        let x0 = x.floor();
        let z0 = z.floor();
        let (ix, iz) = (x0 as i64, z0 as i64);
        let (fx, fz) = (x - x0, z - z0);
        let u = fx * fx * fx * (fx * (fx * 6.0 - 15.0) + 10.0);
        let v = fz * fz * fz * (fz * (fz * 6.0 - 15.0) + 10.0);
        let n00 = g_ref(hash2(ix, iz, seed), fx, fz);
        let n10 = g_ref(hash2(ix + 1, iz, seed), fx - 1.0, fz);
        let n01 = g_ref(hash2(ix, iz + 1, seed), fx, fz - 1.0);
        let n11 = g_ref(hash2(ix + 1, iz + 1, seed), fx - 1.0, fz - 1.0);
        let nx0 = n00 + u * (n10 - n00);
        let nx1 = n01 + u * (n11 - n01);
        (nx0 + v * (nx1 - nx0)) * 0.7071
    }

    /// The table of gradients and the remembered cell give the values the
    /// first form gave (a zero may differ in sign, which no sum keeps):
    /// the terrain built on this function must not move.
    #[test]
    fn grad2_is_what_it_was() {
        let mut state = 0x1234_5678_9ABC_DEF0u64;
        let mut next = || {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 11) as f64 / (1u64 << 53) as f64
        };
        let mut cell = Cell::NONE;
        let (mut x, mut z) = (0.0f64, 0.0f64);
        for i in 0..2_000_000u32 {
            // runs of neighbours (the cell is reused), jumps, lattice
            // points exactly on cell corners and edges
            match i % 7 {
                0 => {
                    x = (next() - 0.5) * 2.0e6;
                    z = (next() - 0.5) * 2.0e6;
                }
                1 => {
                    x = x.floor();
                }
                2 => {
                    z = z.floor() + 0.5;
                }
                _ => {
                    x += (next() - 0.5) * 0.3;
                    z += (next() - 0.5) * 0.3;
                }
            }
            let seed = if i % 1000 < 500 { 42 } else { 43 };
            let a = grad2_ref(x, z, seed);
            let b = grad2_at(x, z, seed, &mut cell);
            let c = grad2(x, z, seed);
            assert!(a == b && a == c, "{x} {z}: {a} {b} {c}");
            assert!(a.to_bits() == b.to_bits() || a == 0.0, "{x} {z}: {a:e} {b:e}");
        }
    }
}
