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

/// Can `grad2_x8` be used on this machine? (AVX-512 with 64-bit integer
/// multiplies: the hash is three of them a corner.)
pub fn has_x8() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        static HAS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *HAS.get_or_init(|| {
            std::env::var_os("LV_NOISE_SCALAR").is_none()
                && std::arch::is_x86_feature_detected!("avx512f")
                && std::arch::is_x86_feature_detected!("avx512dq")
        })
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        false
    }
}

/// `grad2` at eight points at once, each with a seed of its own: the very
/// values `grad2` gives, bit for bit (the same operations in the same
/// order, eight abreast; nothing is fused or reordered). A terrain height
/// is twenty-eight octaves of this noise, and one at a time they were a
/// third of all the time a world's generation takes.
///
/// # Safety
/// Only where `has_x8()` says so.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f,avx512dq")]
pub unsafe fn grad2_x8(x: &[f64; 8], z: &[f64; 8], seed: &[u64; 8]) -> [f64; 8] {
    use std::arch::x86_64::*;
    let vx = _mm512_loadu_pd(x.as_ptr());
    let vz = _mm512_loadu_pd(z.as_ptr());
    const FLOOR: i32 = _MM_FROUND_TO_NEG_INF | _MM_FROUND_NO_EXC;
    let x0 = _mm512_roundscale_pd::<FLOOR>(vx);
    let z0 = _mm512_roundscale_pd::<FLOOR>(vz);
    let ix = _mm512_cvttpd_epi64(x0);
    let iz = _mm512_cvttpd_epi64(z0);
    let fx = _mm512_sub_pd(vx, x0);
    let fz = _mm512_sub_pd(vz, z0);
    // quintic fade: f * f * f * (f * (f * 6 - 15) + 10)
    let (six, fifteen, ten) = (_mm512_set1_pd(6.0), _mm512_set1_pd(15.0), _mm512_set1_pd(10.0));
    let fade = |f: __m512d| {
        let cube = _mm512_mul_pd(_mm512_mul_pd(f, f), f);
        let poly = _mm512_add_pd(_mm512_mul_pd(f, _mm512_sub_pd(_mm512_mul_pd(f, six), fifteen)), ten);
        _mm512_mul_pd(cube, poly)
    };
    let u = fade(fx);
    let v = fade(fz);

    // hash2 of the four corners (ix + dx, iz + dz): the first two
    // multiplies of a corner are those of the cell's, plus a constant
    let c1 = _mm512_set1_epi64(0x9E3779B97F4A7C15u64 as i64);
    let c2 = _mm512_set1_epi64(0xC2B2AE3D27D4EB4Fu64 as i64);
    let c3 = _mm512_set1_epi64(0xBF58476D1CE4E5B9u64 as i64);
    let c4 = _mm512_set1_epi64(0x94D049BB133111EBu64 as i64);
    let vs = _mm512_loadu_si512(seed.as_ptr() as *const _);
    let ax0 = _mm512_mullo_epi64(ix, c1);
    let ax1 = _mm512_add_epi64(ax0, c1);
    let bz0 = _mm512_mullo_epi64(iz, c2);
    let bz1 = _mm512_add_epi64(bz0, c2);
    let seven = _mm512_set1_epi64(7);
    let finish = |a: __m512i, b: __m512i| {
        let mut h = _mm512_xor_si512(_mm512_xor_si512(vs, a), b);
        h = _mm512_mullo_epi64(_mm512_xor_si512(h, _mm512_srli_epi64::<30>(h)), c3);
        h = _mm512_mullo_epi64(_mm512_xor_si512(h, _mm512_srli_epi64::<27>(h)), c4);
        h = _mm512_xor_si512(h, _mm512_srli_epi64::<31>(h));
        _mm512_and_si512(h, seven)
    };
    let g00 = finish(ax0, bz0);
    let g10 = finish(ax1, bz0);
    let g01 = finish(ax0, bz1);
    let g11 = finish(ax1, bz1);

    // the 8 gradient directions, by table
    const R: f64 = std::f64::consts::SQRT_2;
    let gxt = _mm512_setr_pd(1.0, 1.0, -1.0, -1.0, R, -R, 0.0, 0.0);
    let gzt = _mm512_setr_pd(1.0, -1.0, 1.0, -1.0, 0.0, 0.0, R, -R);
    let dot = |g: __m512i, dx: __m512d, dz: __m512d| {
        _mm512_add_pd(
            _mm512_mul_pd(_mm512_permutexvar_pd(g, gxt), dx),
            _mm512_mul_pd(_mm512_permutexvar_pd(g, gzt), dz),
        )
    };
    let one = _mm512_set1_pd(1.0);
    let (fx1, fz1) = (_mm512_sub_pd(fx, one), _mm512_sub_pd(fz, one));
    let n00 = dot(g00, fx, fz);
    let n10 = dot(g10, fx1, fz);
    let n01 = dot(g01, fx, fz1);
    let n11 = dot(g11, fx1, fz1);
    let nx0 = _mm512_add_pd(n00, _mm512_mul_pd(u, _mm512_sub_pd(n10, n00)));
    let nx1 = _mm512_add_pd(n01, _mm512_mul_pd(u, _mm512_sub_pd(n11, n01)));
    let r = _mm512_mul_pd(
        _mm512_add_pd(nx0, _mm512_mul_pd(v, _mm512_sub_pd(nx1, nx0))),
        _mm512_set1_pd(0.7071),
    );
    let mut out = [0f64; 8];
    _mm512_storeu_pd(out.as_mut_ptr(), r);
    out
}

/// `grad2` at each of `n` points (at most 32), eight at a time: see
/// `grad2_x8`. `x`, `z` and `seed` are read, and `out` written, up to the
/// next whole eight.
///
/// # Safety
/// Only where `has_x8()` says so.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f,avx512dq")]
pub unsafe fn grad2_many(x: &[f64; 32], z: &[f64; 32], seed: &[u64; 32], n: usize, out: &mut [f64; 32]) {
    let mut i = 0;
    while i < n {
        let r = grad2_x8(
            x[i..i + 8].try_into().unwrap(),
            z[i..i + 8].try_into().unwrap(),
            seed[i..i + 8].try_into().unwrap(),
        );
        out[i..i + 8].copy_from_slice(&r);
        i += 8;
    }
}

#[cfg(all(test, target_arch = "x86_64"))]
mod x8_tests {
    use super::*;

    /// Eight at a time gives the bits one at a time gives.
    #[test]
    fn x8_is_grad2() {
        if !has_x8() {
            eprintln!("x8_is_grad2: no AVX-512 here, nothing compared");
            return;
        }
        let mut s = 0x1234_5678_9ABC_DEFFu64;
        let mut rnd = || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s
        };
        for round in 0..20_000 {
            let mut x = [0f64; 8];
            let mut z = [0f64; 8];
            let mut seed = [0u64; 8];
            for k in 0..8 {
                // (from a fraction of a cell to millions of them, both signs)
                let scale = 10f64.powi((rnd() % 9) as i32 - 2);
                x[k] = ((rnd() >> 11) as f64 / (1u64 << 53) as f64 - 0.5) * scale;
                z[k] = ((rnd() >> 11) as f64 / (1u64 << 53) as f64 - 0.5) * scale;
                if round % 7 == 0 {
                    x[k] = x[k].round(); // (on the lattice)
                }
                seed[k] = rnd();
            }
            let got = unsafe { grad2_x8(&x, &z, &seed) };
            for k in 0..8 {
                let want = grad2(x[k], z[k], seed[k]);
                assert_eq!(got[k].to_bits(), want.to_bits(), "at {} {} seed {}", x[k], z[k], seed[k]);
            }
        }
        eprintln!("x8_is_grad2: 160000 values compared, bit for bit");
    }
}
