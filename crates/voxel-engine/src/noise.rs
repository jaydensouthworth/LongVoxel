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

/// 2D gradient noise, output in about [-1, 1].
pub fn grad2(x: f64, z: f64, seed: u64) -> f64 {
    let x0 = x.floor();
    let z0 = z.floor();
    let (ix, iz) = (x0 as i64, z0 as i64);
    let (fx, fz) = (x - x0, z - z0);
    // quintic fade
    let u = fx * fx * fx * (fx * (fx * 6.0 - 15.0) + 10.0);
    let v = fz * fz * fz * (fz * (fz * 6.0 - 15.0) + 10.0);

    #[inline]
    fn g(h: u64, fx: f64, fz: f64) -> f64 {
        // 8 gradient directions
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
    let n00 = g(hash2(ix, iz, seed), fx, fz);
    let n10 = g(hash2(ix + 1, iz, seed), fx - 1.0, fz);
    let n01 = g(hash2(ix, iz + 1, seed), fx, fz - 1.0);
    let n11 = g(hash2(ix + 1, iz + 1, seed), fx - 1.0, fz - 1.0);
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
    let mut v = 0.0;
    let mut skipped = 0.0;
    for (i, o) in octaves.iter().enumerate() {
        if 1.0 / o.freq < 2.0 * step {
            skipped += o.amp;
            continue;
        }
        v += o.amp * grad2(x * o.freq, z * o.freq, seed.wrapping_add(i as u64 * 1013));
    }
    (v, skipped)
}

/// Ridged variant: each octave contributes amp * (1 - |noise|)  (sharp crests).
pub fn ridged(x: f64, z: f64, seed: u64, octaves: &[Octave], step: f64) -> (f64, f64) {
    let mut v = 0.0;
    let mut skipped = 0.0;
    let mut weight = 1.0;
    for (i, o) in octaves.iter().enumerate() {
        if 1.0 / o.freq < 2.0 * step {
            skipped += o.amp * weight;
            continue;
        }
        let n = grad2(x * o.freq, z * o.freq, seed.wrapping_add(i as u64 * 2027));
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
