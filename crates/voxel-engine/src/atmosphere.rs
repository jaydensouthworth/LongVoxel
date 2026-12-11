//! CPU mirror of `shaders/atmo.glsl`.
//!
//! The shaders evaluate the sky per pixel; this side integrates the same
//! model once per frame for the terms a surface needs: the sun's colour
//! after its trip through the air, and the sky's irradiance on up-, side-
//! and down-facing surfaces.

use glam::Vec3;

const BETA_R: Vec3 = Vec3::new(5.8e-6, 13.5e-6, 33.1e-6);
const H_R: f32 = 8000.0;
const HAZE_REF_ALT: f32 = 800.0;

/// Sun and air. Content sets this; nothing about it is baked into shaders.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Environment {
    /// Unit vector toward the sun.
    pub sun_dir: Vec3,
    /// Angular radius in radians (the real sun is 0.0047; larger softens shadows).
    pub sun_radius: f32,
    /// Sun irradiance above the atmosphere, engine units.
    pub sun_intensity: f32,
    /// Haze extinction at 800 m altitude, 1/m.
    pub haze: f32,
    /// Haze scale height, m.
    pub haze_height: f32,
    pub exposure: f32,
}

impl Environment {
    pub fn with_sun_angles(azimuth_deg: f32, elevation_deg: f32) -> Self {
        let (az, el) = (azimuth_deg.to_radians(), elevation_deg.to_radians());
        Self {
            sun_dir: Vec3::new(az.cos() * el.cos(), el.sin(), az.sin() * el.cos()),
            sun_radius: 0.012,
            sun_intensity: 1.75,
            haze: 1.1e-5,
            haze_height: 1400.0,
            exposure: 1.0,
        }
    }
}

impl Default for Environment {
    fn default() -> Self {
        Self::with_sun_angles(125.0, 34.0)
    }
}

/// Per-frame lighting terms derived from an [`Environment`].
#[derive(Clone, Copy, Debug)]
pub struct SkyTerms {
    pub sun_color: Vec3,
    pub amb_up: Vec3,
    pub amb_side: Vec3,
    pub amb_down: Vec3,
}

fn air_mass(sy: f32) -> f32 {
    let sy = sy.max(0.0);
    1.0 / (sy + 0.025 * (-11.0 * sy).exp())
}

fn vexp(v: Vec3) -> Vec3 {
    Vec3::new(v.x.exp(), v.y.exp(), v.z.exp())
}

fn sun_transmittance(env: &Environment, alt: f32) -> Vec3 {
    let rho_r = (-alt / H_R).exp();
    let rho_m = (-(alt - HAZE_REF_ALT) / env.haze_height).exp();
    let tau = (BETA_R * H_R * rho_r + Vec3::splat(env.haze * env.haze_height * rho_m))
        * air_mass(env.sun_dir.y);
    vexp(-tau)
}

/// Sky radiance (times pi) without the sun disc; matches `skyRadiance`.
fn sky_radiance(env: &Environment, d: Vec3, alt: f32) -> Vec3 {
    let rho_r = (-alt / H_R).exp();
    let rho_m = (-(alt - HAZE_REF_ALT) / env.haze_height).exp();
    let beta_r = BETA_R * rho_r;
    let beta_m = env.haze * rho_m;
    let mu = d.dot(env.sun_dir);
    let p_r = 0.059_683_1 * (1.0 + mu * mu);
    let g = 0.76f32;
    let p_m = 0.079_577_5 * (1.0 - g * g) / (1.0 + g * g - 2.0 * g * mu).powf(1.5);
    let e_sun = env.sun_intensity * sun_transmittance(env, alt);
    let s = e_sun * (beta_r * p_r + Vec3::splat(beta_m * p_m)) / (beta_r + Vec3::splat(beta_m));
    let ms = s.dot(Vec3::new(0.2126, 0.7152, 0.0722));
    let src = s * 1.15 + Vec3::splat(ms) * 0.35;
    let m = air_mass(d.y);
    let tau = beta_r * H_R * m + Vec3::splat(beta_m * env.haze_height * m);
    src * (Vec3::ONE - vexp(-tau)) * std::f32::consts::PI
}

/// Integrate the model for a camera at `alt` meters.
pub fn sky_terms(env: &Environment, alt: f32) -> SkyTerms {
    let sun_color = env.sun_intensity * sun_transmittance(env, alt);

    // Fibonacci sphere; irradiance E(n) = (4/N) * sum L_pi(w) * max(n.w, 0)
    const N: usize = 256;
    let golden = std::f32::consts::PI * (3.0 - 5f32.sqrt());
    let mut up = Vec3::ZERO;
    let mut side = [Vec3::ZERO; 4];
    let mut sky_dirs = [(Vec3::ZERO, Vec3::ZERO); N];
    for (i, slot) in sky_dirs.iter_mut().enumerate() {
        let y = 1.0 - 2.0 * (i as f32 + 0.5) / N as f32;
        let r = (1.0 - y * y).max(0.0).sqrt();
        let a = golden * i as f32;
        let d = Vec3::new(a.cos() * r, y, a.sin() * r);
        let l = if y > 0.0 {
            sky_radiance(env, d, alt)
        } else {
            Vec3::ZERO
        };
        *slot = (d, l);
        up += l * d.y.max(0.0);
    }
    up *= 4.0 / N as f32;
    // what the ground sends back up: vegetation-ish albedo under sun + sky
    let ground_albedo = Vec3::new(0.105, 0.125, 0.070);
    let ground = ground_albedo * (sun_color * env.sun_dir.y.max(0.0) * 0.75 + up);
    let mut down = Vec3::ZERO;
    let side_n = [Vec3::X, Vec3::NEG_X, Vec3::Z, Vec3::NEG_Z];
    for (d, l) in sky_dirs {
        let l = if d.y > 0.0 { l } else { ground };
        for (k, n) in side_n.iter().enumerate() {
            side[k] += l * n.dot(d).max(0.0);
        }
        down += l * (-d.y).max(0.0);
    }
    let side = (side[0] + side[1] + side[2] + side[3]) * (1.0 / N as f32);
    SkyTerms {
        sun_color,
        amb_up: up,
        amb_side: side,
        amb_down: down * (4.0 / N as f32),
    }
}
