//! CPU mirror of `shaders/atmo.glsl`.
//!
//! The shaders evaluate the sky per pixel; this side integrates the same
//! model once per frame for the terms a surface needs: the sun's colour
//! after its trip through the air, and the sky's irradiance on up-, side-
//! and down-facing surfaces.

use glam::Vec3;
use std::sync::LazyLock;

const BETA_R: Vec3 = Vec3::new(5.8e-6, 13.5e-6, 33.1e-6);
const H_R: f32 = 8000.0;
const HAZE_REF_ALT: f32 = 800.0;

/// A background independent of altitude. Useful in vacuum, indoor
/// stages and games with an art-directed solid clear colour. Lighting is
/// independent of the camera's exposure and the visible star field.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Backdrop {
    /// Linear colour before tone mapping.
    pub color: Vec3,
    /// Diffuse light incident from all directions.
    pub ambient: Vec3,
    /// Zero for a uniform background. Otherwise linear star brightness.
    pub stars: f32,
    pub seed: u32,
}

/// A finite bank of fine scatterers in world metres. The relative
/// density at normalised radius r is (1 - r²)² inside the ellipsoid,
/// and zero outside. This is a view effect, independent of global
/// sky lighting and of the simulation's advected gas grids.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MistBank {
    pub center: glam::DVec3,
    pub radii: Vec3,
    /// Peak extinction coefficient, per metre.
    pub extinction: f32,
}

impl MistBank {
    pub(crate) fn params(self, eye: glam::DVec3) -> [[f32; 4]; 2] {
        let off = (eye - self.center).as_vec3();
        if !off.is_finite() || !self.radii.is_finite() || self.radii.min_element() < 0.001
            || !self.extinction.is_finite() || self.extinction <= 0.
        {
            return [[0.; 4]; 2];
        }
        [off.extend(self.extinction).to_array(), self.radii.recip().extend(0.).to_array()]
    }
}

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
    pub mist: Option<MistBank>,
    /// Fractional strength of the high, sunlit cloud sheet. Zero disables
    /// both the visible layer and its diffuse contribution.
    pub cirrus: f32,
    /// East and south offsets in metres, for adjacent local scenes.
    pub cirrus_offset_m: [f32; 2],
    /// Linear diffuse reflectance of the surrounding ground. Used only
    /// for the lower hemisphere of daylight in an atmosphere.
    pub ground_albedo: Vec3,
    /// RGB multiplier for indirect daylight. Does not affect the visible
    /// sky, the direct beam, an authored backdrop, or artificial sources.
    pub ambient_gain: Vec3,
    /// Linear RGB gain of scattered skylight. The horizon, the solar
    /// disc and the light arriving directly from the sun stay neutral.
    pub sky_tint: Vec3,
    pub exposure: f32,
    pub backdrop: Option<Backdrop>,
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
            mist: None,
            cirrus: 0.,
            cirrus_offset_m: [0.; 2],
            ground_albedo: Vec3::new(0.105, 0.125, 0.070),
            ambient_gain: Vec3::ONE,
            sky_tint: Vec3::ONE,
            exposure: 1.0,
            backdrop: None,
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
    /// Relative Rayleigh air density at the eye.
    pub air_density: f32,
    /// Haze extinction at the eye, 1/m.
    pub haze_extinction: f32,
    pub sun_color: Vec3,
    pub amb_up: Vec3,
    pub amb_side: Vec3,
    pub amb_down: Vec3,
}

// Isotropic redistribution after a second scatter. Approximate the
// chance of a second interaction over two vertical optical depths.
// Evaluate once per frame rather than in the surface and reflection rays.
fn diffuse_phase(depth: f32) -> f32 {
    (1. - (-2. * depth).exp()) * 0.079_577_5
}

impl SkyTerms {
    pub(crate) fn secondary(&self, env: &Environment) -> f32 {
        diffuse_phase(BETA_R.y * self.air_density * H_R + self.haze_extinction * env.haze_height)
    }
}

fn air_mass(sy: f32) -> f32 {
    let sy = sy.max(0.0);
    1.0 / (sy + 0.025 * (-11.0 * sy).exp())
}

fn vexp(v: Vec3) -> Vec3 {
    Vec3::new(v.x.exp(), v.y.exp(), v.z.exp())
}

/// Fibonacci directions and their relative air masses are shared by every frame.
const SAMPLE_COUNT: usize = 256;
static SKY_DIRECTIONS: LazyLock<[(Vec3, f32); SAMPLE_COUNT]> = LazyLock::new(|| {
    let golden = std::f32::consts::PI * (3.0 - 5f32.sqrt());
    std::array::from_fn(|i| {
        let y = 1.0 - 2.0 * (i as f32 + 0.5) / SAMPLE_COUNT as f32;
        let r = (1.0 - y * y).max(0.0).sqrt();
        let a = golden * i as f32;
        (Vec3::new(a.cos() * r, y, a.sin() * r), air_mass(y))
    })
});

/// Sky radiance (times pi) without the sun disc; matches `skyRadiance`.
fn sky_radiance(
    env: &Environment,
    d: Vec3,
    m: f32,
    beta_r: Vec3,
    beta_m: f32,
    e_sun: Vec3,
    secondary: f32,
) -> Vec3 {
    let mu = d.dot(env.sun_dir);
    let p_r = 0.059_683_1 * (1.0 + mu * mu);
    let g = 0.76f32;
    let p_m = 0.079_577_5 * (1.0 - g * g) / (1.0 + g * g - 2.0 * g * mu).powf(1.5);
    let mist = beta_m * env.haze_height;
    let t = (d.y / mist.max(0.08)).clamp(0., 1.);
    let share = t * t * (3. - 2. * t);
    let ray = beta_r * (env.haze_height + share * (H_R - env.haze_height));
    let phase = (ray * p_r + Vec3::splat(mist * p_m))
        / (ray + Vec3::splat(mist)).max(Vec3::splat(1e-25));
    let src = e_sun * (phase + Vec3::splat(secondary));
    let vertical = beta_r * H_R + Vec3::splat(mist);
    let lift = (vertical * (0.5 * share * air_mass(env.sun_dir.y))).min(Vec3::splat(4.));
    let f = (d.y / 0.24).clamp(0., 1.);
    let tint = Vec3::ONE.lerp(env.sky_tint.max(Vec3::ZERO), f * f * (3. - 2. * f));
    src * vexp(lift) * (Vec3::ONE - vexp(-vertical * m)) * std::f32::consts::PI * tint
}

/// Integrate the model for a camera at `alt` meters.
pub fn sky_terms(env: &Environment, alt: f32) -> SkyTerms {
    if let Some(background) = env.backdrop {
        return SkyTerms {
            air_density: 0.,
            haze_extinction: 0.,
            sun_color: Vec3::splat(env.sun_intensity),
            amb_up: background.ambient,
            amb_side: background.ambient,
            amb_down: background.ambient,
        };
    }
    let air_density = (-alt / H_R).exp();
    let haze_density = (-(alt - HAZE_REF_ALT) / env.haze_height).exp();
    let beta_r = BETA_R * air_density;
    let haze_extinction = env.haze * haze_density;
    let secondary = diffuse_phase(BETA_R.y * air_density * H_R + haze_extinction * env.haze_height);
    let tau = (BETA_R * H_R * air_density + Vec3::splat(env.haze * env.haze_height * haze_density))
        * air_mass(env.sun_dir.y);
    // Thin ice cloud redistributes some direct light into the sky.
    // Use its mean opacity for diffuse lighting. The exact wisps are
    // resolved only in the open sky and reflections.
    let cover = env.cirrus.clamp(0., 1.) * ((10_000. - alt) / 2000.).clamp(0., 1.);
    let direct = env.sun_intensity * vexp(-tau);
    let sun_color = direct * (1. - 0.13 * cover);
    let scatter = direct * (0.108 * cover * env.sun_dir.y.max(0.).sqrt());

    // Irradiance E(n) = (4/N) * sum L_pi(w) * max(n.w, 0).
    let mut up = Vec3::ZERO;
    let mut side = [Vec3::ZERO; 4];
    let add_side = |side: &mut [Vec3; 4], d: Vec3, l: Vec3| {
        side[0] += l * d.x.max(0.0);
        side[1] += l * (-d.x).max(0.0);
        side[2] += l * d.z.max(0.0);
        side[3] += l * (-d.z).max(0.0);
    };
    let (sky_dirs, ground_dirs) = SKY_DIRECTIONS.split_at(SAMPLE_COUNT / 2);
    for &(d, m) in sky_dirs {
        let l = sky_radiance(env, d, m, beta_r, haze_extinction, sun_color, secondary) + scatter;
        up += l * d.y;
        add_side(&mut side, d, l);
    }
    up *= 4.0 / SAMPLE_COUNT as f32;
    // The lower hemisphere sends back a share of the sun and sky. This
    // single diffuse bounce changes neither the direct sun nor the sky.
    let ground_albedo = env.ground_albedo.clamp(Vec3::ZERO, Vec3::ONE);
    let ground = ground_albedo * (sun_color * env.sun_dir.y.max(0.0) * 0.75 + up);
    let mut down = Vec3::ZERO;
    for &(d, _) in ground_dirs {
        add_side(&mut side, d, ground);
        down += ground * (-d.y);
    }
    let side = (side[0] + side[1] + side[2] + side[3]) * (1.0 / SAMPLE_COUNT as f32);
    let gain = env.ambient_gain.max(Vec3::ZERO);
    SkyTerms {
        air_density,
        haze_extinction,
        sun_color,
        amb_up: up * gain,
        amb_side: side * gain,
        amb_down: down * (4.0 / SAMPLE_COUNT as f32) * gain,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tinted_zenith_also_colours_indirect_light_but_leaves_the_beam_intact() {
        let env = Environment::default();
        let a = sky_terms(&env, 910.);
        let b = sky_terms(&Environment { sky_tint: Vec3::new(0.5, 1., 1.5), ..env }, 910.);
        assert_eq!(a.sun_color, b.sun_color);
        assert_eq!(a.haze_extinction, b.haze_extinction);
        assert_eq!(a.amb_up.y, b.amb_up.y);
        assert!(a.amb_up.x > b.amb_up.x && a.amb_up.z < b.amb_up.z);
    }

    #[test]
    fn indirect_gain_leaves_the_sky_and_beam_unchanged() {
        let env = Environment::default();
        let gain = Vec3::new(0.52, 1.25, 1.58);
        let a = sky_terms(&env, 100.);
        let b = sky_terms(&Environment { ambient_gain: gain, ..env }, 100.);
        assert_eq!(a.sun_color, b.sun_color);
        assert_eq!(a.haze_extinction, b.haze_extinction);
        assert_eq!(a.amb_up * gain, b.amb_up);
        assert_eq!(a.amb_side * gain, b.amb_side);
        assert_eq!(a.amb_down * gain, b.amb_down);
    }

    /// Looking up from dusty ground, the same column of haze gives
    /// the same result regardless of how near the ground it settles.
    #[test]
    fn thin_haze_layer_does_not_hide_clear_air_above_it() {
        let air = Environment { haze: 0.0002, haze_height: 900., ..Environment::default() };
        let high = Environment { haze: 0.00005, haze_height: 3600., ..air };
        let zenith = |env: Environment| {
            let x = sky_terms(&env, HAZE_REF_ALT);
            sky_radiance(
                &env, Vec3::Y, air_mass(1.), x.air_density * BETA_R,
                x.haze_extinction, x.sun_color, x.secondary(&env),
            )
        };
        let low = zenith(air);
        assert!((low - zenith(high)).abs().max_element() < 1e-6);
        assert!(low.z > low.x * 1.5 && low.z > 0.06, "{low:?}");
    }

    #[test]
    fn a_vacuum_scatter_path_is_finite_and_dark() {
        let env = Environment { haze: 0., ..Environment::default() };
        let s = sky_terms(&env, 1e6);
        let outside = sky_radiance(
            &env, Vec3::Y, air_mass(1.), s.air_density * BETA_R,
            s.haze_extinction, s.sun_color, s.secondary(&env),
        );
        assert_eq!(outside, Vec3::ZERO);
    }

    #[test]
    fn ground_reflects_sun_and_sky_into_shade() {
        let mut env = Environment::default();
        let grass = sky_terms(&env, 175.);
        env.ground_albedo = Vec3::splat(0.4);
        let light = sky_terms(&env, 175.);
        assert_eq!(light.sun_color, grass.sun_color);
        assert_eq!(light.amb_up, grass.amb_up);
        assert!(light.amb_side.cmpgt(grass.amb_side).all());
        assert!(light.amb_down.cmpgt(grass.amb_down).all());
        env.ground_albedo = Vec3::new(-0.1, 0.4, 2.);
        let mixed = sky_terms(&env, 175.);
        assert_eq!(mixed.amb_down.x, 0.);
        assert_eq!(mixed.amb_down.y, light.amb_down.y);
        assert!((mixed.amb_down.z * 0.4 - light.amb_down.z).abs() < 1e-5);
    }

    #[test]
    fn ice_scatters_daylight_only_below_the_sheet_in_air() {
        let air = Environment::default();
        let layer = Environment { cirrus: 1.0, ..air };
        let clear = sky_terms(&air, 320.);
        let cloud = sky_terms(&layer, 320.);
        assert!(cloud.sun_color.cmplt(clear.sun_color).all());
        assert!(cloud.amb_up.x > clear.amb_up.x);
        let compare = |a: SkyTerms, b: SkyTerms| {
            assert_eq!(a.sun_color, b.sun_color);
            assert_eq!(a.amb_up, b.amb_up);
            assert_eq!(a.amb_side, b.amb_side);
            assert_eq!(a.amb_down, b.amb_down);
        };
        compare(sky_terms(&layer, 10500.), sky_terms(&air, 10500.));
        let backdrop = Some(Backdrop {
            color: Vec3::ZERO,
            ambient: Vec3::splat(0.04),
            stars: 0.4,
            seed: 723,
        });
        compare(
            sky_terms(&Environment { backdrop, ..air }, 0.),
            sky_terms(&Environment { backdrop, ..layer }, 0.),
        );
    }
}
