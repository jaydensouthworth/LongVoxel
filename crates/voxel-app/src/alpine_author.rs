//! Place the Alpine setting for a given seed and starting point. The ordinary
//! scene reads the checked-in layer. The author command and CLI variants
//! use this same calculation to place the storm, the meadow and the tour.

use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use voxel_engine::alpine::{AlpineSource, LAKE_LEVEL_M};
use voxel_engine::alpine_effects::{alpine_tour, RAIN_FROM_SPAWN_M, RAIN_RADIUS_M};
use voxel_engine::VOXEL_SIZE_M;
use voxel_scene::effects::{Cloud, Emitter, ParticleZone, Wind, WindZone};
use voxel_scene::kinds::{Air, Rot, Spawn, Sun, Tour, Transform, View};
use voxel_scene::file::raw_of;
use voxel_scene::{IdText, Layer, Over, Part, Record, Role};

pub const SETTING: &str = "alpine/setting";

/// Flight settings on the spawn view, in the units the viewer uses.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Flight {
    pub speed_m_s: f32,
    pub over_ground_m: f32,
    pub weave_rad: f32,
    pub look_ahead_m: [f32; 3],
}

impl Default for Flight {
    fn default() -> Self {
        Self { speed_m_s: 40.0, over_ground_m: 34.0, weave_rad: 0.45, look_ahead_m: [40.0, 90.0, 160.0] }
    }
}

impl Part for Flight {
    const NAME: &'static str = "viewer:flight";

    fn blank() -> Option<Self> {
        Some(Self::default())
    }
}

fn spawn(source: &AlpineSource, depth: u32) -> [f64; 3] {
    let size = 4i64.pow(depth);
    let center = (size as f32 * VOXEL_SIZE_M) as f64 * 0.5;
    let mut best = (center, center, f64::MIN);
    for dz in -14..=14 {
        for dx in -14..=14 {
            let (x, z) = (center + dx as f64 * 220.0, center + dz as f64 * 220.0);
            let h = source.height_m(x, z, 2.0).0;
            let score = source.forest_density(x, z, h) * 3.0 - (h - 1350.0).abs() / 1500.0;
            if score > best.2 {
                best = (x, z, score);
            }
        }
    }
    // Preserve the viewer's spawn coordinates, including its rounding.
    let y = source.height_m(best.0, best.1, 0.1).0 as f32 + 24.0;
    [best.0 as f32 as f64, y as f64, best.1 as f32 as f64]
}

fn storm_at(source: &AlpineSource, spawn: [f64; 3], offset: [f64; 2]) -> [f64; 3] {
    let (x, z) = (spawn[0] + offset[0], spawn[2] + offset[1]);
    [x, source.height_m(x, z, 1.0).0.max(source.water_level()), z]
}

fn child(id: &str, name: &str, parent: &str) -> Record {
    Record { parent: Some(IdText(parent.to_owned())), ..Record::new(id, name) }
}

fn transform(at: [f64; 3]) -> Transform {
    Transform { at, ..Transform::default() }
}

fn view(row: Record, at: [f64; 3], yaw: f32, pitch: f32) -> Result<Record> {
    row.with(&Transform { at, rot: Rot::YawPitch(yaw, pitch), scale: 1.0 })?.with(&View::default())
}

const STORM_EMITTERS: [(&str, &str, &str, f32, f32); 3] = [
    ("storm.leaves", "leaves torn off", "storm leaves", 150.0, 38.0),
    ("storm.whitecaps", "whitecaps", "whitecaps", 170.0, 6.0),
    ("storm.foam", "shore foam", "shore foam", 900.0, 6.0),
];

/// The setting alone. Its effect definitions are shared with every variant.
pub fn author(seed: i32, depth: u32, pos: Option<[f32; 3]>) -> Result<Layer> {
    author_at_water(seed, depth, pos, LAKE_LEVEL_M)
}

pub fn author_at_water(seed: i32, depth: u32, pos: Option<[f32; 3]>, water_level_m: f64) -> Result<Layer> {
    ensure!((1..=12).contains(&depth), "a detailed tree {depth} levels deep");
    ensure!(water_level_m.is_finite(), "the water level must be finite");
    let source = AlpineSource::new(seed as u64).with_water_level(water_level_m);
    let at = match pos {
        Some(p) => p.map(f64::from),
        None => spawn(&source, depth),
    };
    ensure!(at.iter().all(|v| v.is_finite()), "the starting position must be finite");
    let mut layer = Layer::new(SETTING, Role::Layer);
    let rows = &mut layer.entities;
    rows.push(Record::new("sun", "sun").with(&Sun { azimuth_deg: 125.0, elevation_deg: 34.0, ..Sun::default() })?);
    rows.push(Record::new("air", "air").with(&Air::default())?);
    rows.push(Record::new("wind", "a breeze up the valley").with(&Wind { direction: [0.8, 0.6], strength: 1.25, ..Wind::default() })?);

    rows.push(Record::new("storm", "storm").with(&transform(storm_at(&source, at, RAIN_FROM_SPAWN_M)))?);
    rows.push(
        child("storm.cloud", "storm cloud", "storm")
            .with(&transform([0.0, 150.0, 0.0]))?
            .with(&Cloud { radius_m: 170.0, height_m: 95.0, color: [0.86, 0.87, 0.90], cell_m: 5.0, sun_through: 0.22, veil_per_m: 0.004, seed: 7 })?,
    );
    for (id, kind) in [("storm.rain", "rain"), ("storm.rain-far", "rain, from afar")] {
        rows.push(child(id, kind, "storm").with(&ParticleZone {
            kind: kind.to_owned(), radius_m: RAIN_RADIUS_M, below_m: 110.0, above_m: 150.0,
        })?);
    }
    rows.push(child("storm.wind", "wind under the storm", "storm").with(&WindZone { radius_m: 190.0, extra: 1.6 })?);
    for (id, name, effect, follow_m, ride_m) in STORM_EMITTERS {
        rows.push(child(id, name, "storm").with(&Emitter { effect: effect.to_owned(), follow_m, ride_m, ..Emitter::default() })?);
    }
    let (mx, mz) = (at[0] - 20.0, at[2] - 8.0);
    let meadow_y = source.height_m(mx, mz, 1.0).0;
    rows.push(Record::new("meadow.motes", "motes in the meadow").with(&transform([mx, meadow_y, mz]))?
        .with(&Emitter { effect: "motes".into(), follow_m: 70.0, ride_m: 0.5, ..Emitter::default() })?);
    let mut sparks = Record::new("meadow.sparks", "sparks in the meadow").with(&transform([mx - 5.0, meadow_y + 2.5, mz - 4.0]))?
        .with(&Emitter { effect: "sparks".into(), ..Emitter::default() })?;
    sparks.off = true;
    rows.push(sparks);

    rows.push(view(Record::new("spawn", "spawn"), at, 180.0, -6.0)?.with(&Spawn {})?.with(&Flight::default())?);
    let vista_y = source.height_m(at[0], at[2], 0.1).0 as f32 + crate::VISTA_AGL_M;
    rows.push(view(Record::new("vista", "vista"), [at[0], vista_y as f64, at[2]], 225.0, -6.0)?);

    rows.push(Record::new("tour", "tour"));
    for (i, stop) in alpine_tour(&source, at).into_iter().enumerate() {
        let order = i as u32 + 1;
        let row = child(&format!("tour.{order}"), &format!("tour {order}"), "tour");
        rows.push(view(row, stop.pos, stop.yaw_deg, stop.pitch_deg)?.with(&Tour {
            order, stay_s: stop.stay_s, walk_m_s: stop.walk_m_s, turn_deg_s: stop.turn_deg_s,
            on_foot: stop.on_foot, caption: stop.caption.to_owned(),
        })?);
    }
    let mut registry = voxel_scene::Registry::core();
    registry.part::<Flight>();
    for row in rows {
        for (name, fields) in &mut row.parts.0 {
            if let Some(blank) = registry.part_kind(name).and_then(|kind| kind.blank()) {
                *fields = fields.without(&blank);
            }
        }
    }
    Ok(layer)
}

/// Early Alpine scene files ask the maker for their whole contents. They
/// have no effects file of their own, so supply the original definitions.
pub fn legacy_effects(layer: &mut Layer) -> Result<()> {
    let path = std::path::Path::new("effects.defs.ron");
    let effects = Layer::parse(path, include_str!("../../../assets/scenes/alpine/effects.defs.ron"))?;
    layer.defs.0.extend(effects.defs.0);
    Ok(())
}

/// Transient viewer switches. The setting writer takes none of these.
#[derive(Default)]
pub struct Diagnostics {
    rain_at: Option<[f64; 2]>,
    no_rain: bool,
    no_wind: bool,
    only: Option<String>,
    sparks: bool,
}

impl Diagnostics {
    pub fn from_env() -> Self {
        let rain_at = std::env::var("LV_RAIN_AT").ok().and_then(|v| {
            let (x, z) = v.split_once(',')?;
            let offset = [x.trim().parse::<f64>().ok()?, z.trim().parse::<f64>().ok()?];
            offset.iter().all(|v| v.is_finite()).then_some(offset)
        });
        Self {
            rain_at,
            no_rain: std::env::var_os("LV_NO_RAIN").is_some(),
            no_wind: std::env::var_os("LV_NO_WIND").is_some(),
            only: std::env::var("LV_ONLY").ok(),
            sparks: std::env::var_os("LV_SPARKS").is_some(),
        }
    }

    pub fn active(&self) -> bool {
        self.rain_at.is_some() || self.no_rain || self.no_wind || self.only.is_some() || self.sparks
    }

    /// Overlay only the requested fields. Moving the storm moves its children,
    /// while the tour and emitters edited elsewhere keep their own positions.
    pub fn apply(&self, over: &mut Over, seed: i32, water_level_m: f64, spawn: [f64; 3], rows: &[Record]) -> Result<()> {
        let has = |id| rows.iter().any(|row| row.id.0 == id);
        if let Some(offset) = self.rain_at.filter(|_| has("storm")) {
            let source = AlpineSource::new(seed as u64).with_water_level(water_level_m);
            let at = storm_at(&source, spawn, offset);
            over.entities.entry("storm").parts.entry("Transform").set("at", raw_of(&at)?);
        }
        if self.no_rain {
            for id in ["storm.rain", "storm.rain-far"] {
                if has(id) {
                    over.entities.entry(id).off = Some(true);
                }
            }
        }
        if self.no_wind && has("wind") {
            over.entities.entry("wind").off = Some(true);
        }
        if let Some(only) = &self.only {
            for record in rows {
                if let Some(emitter) = record.parts.get(Emitter::NAME) {
                    if emitter.to::<Emitter>()?.effect == *only {
                        continue;
                    }
                    over.entities.entry(&record.id.0).off = Some(true);
                }
            }
        }
        // The original switches filter ordinary emitters before enabling
        // the periodic spark burst, including in combination with LV_ONLY.
        if self.sparks && has("meadow.sparks") {
            over.entities.entry("meadow.sparks").off = Some(false);
            over.defs.entry("effect").entry("sparks").set("burst_every_s", raw_of(&2.0f32)?);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use voxel_scene::{Overrides, Project, Registry, Scene};

    #[test]
    fn default_author_reproduces_the_checked_in_setting() {
        let mut reg = Registry::core();
        crate::alpine_content::register(&mut reg);
        assert_eq!(
            author(1337, 10, None).unwrap().text(Some(&reg)),
            include_str!("../../../assets/scenes/alpine/setting.layer.ron")
        );
    }

    #[test]
    fn diagnostics_filter_the_current_entities_and_preserve_the_files() {
        let mut reg = Registry::core();
        crate::alpine_content::register(&mut reg);
        let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
        let path = project.scene("alpine");
        let mut over = Overrides::default();
        // An editor has changed which effect a second emitter uses.
        over.overlay.entities.entry("storm.leaves").parts.entry("Emitter").set("effect", raw_of(&"motes").unwrap());
        let base = Scene::read(&path, &reg, &over).unwrap();
        let diag = Diagnostics { rain_at: Some([7.5, -24.25]), no_rain: true, no_wind: true, only: Some("motes".into()), sparks: true };
        diag.apply(&mut over.overlay, 1337, LAKE_LEVEL_M, base.start().at, &base.stage().entities).unwrap();
        let changed = Scene::read(&path, &reg, &over).unwrap();
        let effects = changed.effects();
        assert_eq!(
            effects.emitters.iter().map(|e| effects.particle_effects[e.effect].name.as_str()).collect::<Vec<_>>(),
            ["motes", "motes", "sparks"],
        );
        assert_eq!(effects.particle_effects.iter().find(|fx| fx.name == "sparks").unwrap().burst_every_s, 2.0);
        assert!(effects.particle_zones.is_empty());
        assert!(effects.wind.is_none());
        let at = base.start().at;
        let x = at[0] + 7.5;
        let z = at[2] - 24.25;
        let ground = AlpineSource::new(1337).height_m(x, z, 1.0).0.max(LAKE_LEVEL_M);
        assert_eq!(effects.clouds[0].base, [x, ground + 150.0, z]);
        assert_eq!(effects.wind_zones[0].center, [x, z]);
        assert_eq!(changed.tour().unwrap(), base.tour().unwrap());
        assert!(changed.stack().dirty().is_empty());
        let reopened = Scene::read(&path, &reg, &Overrides::default()).unwrap();
        assert_eq!(reopened.effects().particle_zones.len(), 2);
        assert_eq!(reopened.effects().emitters.len(), 4);
        assert!(reopened.effects().wind.is_some());
    }
}
