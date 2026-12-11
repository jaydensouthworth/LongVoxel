//! The test viewer's tool bindings, read from a scene's `extra.viewer`.
//! The same bindings drive scripted digs and pours in headless runs.
use anyhow::{anyhow, ensure, Context as _, Result};
use serde::Deserialize;
use voxel_scene::Scene;

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct ViewerTools {
    pub build: String,
    /// Empty means the simulation's existing sheet material.
    pub pour: String,
    pub dig: DigEffects,
}

impl Default for ViewerTools {
    fn default() -> Self {
        Self {
            build: "rock".into(),
            pour: String::new(),
            dig: DigEffects::default(),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct DigEffects {
    pub flash: String,
    pub fire: String,
    /// Prefixes used to pick rubble by its colour.
    pub bits: String,
    pub lumps: String,
    pub smoke: String,
    pub dust: String,
}

impl Default for DigEffects {
    fn default() -> Self {
        Self {
            flash: "blast flash".into(),
            fire: "blast fire".into(),
            bits: "rubble".into(),
            lumps: "debris".into(),
            smoke: "smoke".into(),
            dust: "dust".into(),
        }
    }
}

impl ViewerTools {
    pub fn read(scene: &Scene) -> Result<Self> {
        match scene.stage().extra.get("viewer") {
            Some(raw) => raw
                .into_rust()
                .with_context(|| format!("{}: extra.viewer", scene.name())),
            None => Ok(Self::default()),
        }
    }

    pub fn build_material(&self, scene: &Scene) -> Result<u8> {
        scene.material(&self.build).ok_or_else(|| {
            anyhow!(
                "{} has no material {:?} to build with",
                scene.name(),
                self.build
            )
        })
    }

    /// The sheet backend supports one liquid. A tool can name it, and a
    /// request for another material must leave the simulation untouched.
    pub fn check_pour(&self, scene: &Scene, sheet: Option<u8>) -> Result<()> {
        let sheet = sheet.context("this scene has no liquid sheets to pour into")?;
        if !self.pour.is_empty() {
            let id = scene.material(&self.pour).with_context(|| {
                format!("{} has no material {:?} to pour", scene.name(), self.pour)
            })?;
            ensure!(
                id == sheet,
                "the pour tool selects {:?}, but this simulation's sheets use {:?}",
                self.pour,
                scene.materials().name(sheet)
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use voxel_scene::{file::raw, Layer, Overrides, Project, Registry, Stack};

    fn yard(viewer: Option<&str>) -> Scene {
        let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
        let mut root = Layer::read(&project.scene("yard")).unwrap();
        root.extra.remove("viewer");
        if let Some(tools) = viewer {
            root.extra.insert("viewer".into(), raw(tools).unwrap());
        }
        root.define("sim", "gases", &voxel_scene::sim::Gases::default())
            .unwrap();
        for gas in ["mist", "powder", "smoke", "dust"] {
            root.define("gas", gas, &voxel_scene::kinds::GasDef::default())
                .unwrap();
        }
        let reg = Registry::core();
        let over = Overrides::default();
        Scene::of(Stack::open_layer(root, &reg, &over).unwrap(), &reg, &over).unwrap()
    }

    #[test]
    fn tools_select_the_scenes_materials_and_effects() {
        let scene = yard(Some(
            r#"(build:"oak", pour:"water", dig:(flash:"fizz", fire:"sparks", smoke:"mist", dust:"powder", bits:"chips", lumps:"chunks"))"#,
        ));
        let tools = ViewerTools::read(&scene).unwrap();
        assert_eq!(tools.build_material(&scene).unwrap(), 3);
        assert!(tools.check_pour(&scene, Some(4)).is_ok());
        assert_eq!(
            crate::scene_sim::dig_throws(&tools.dig, 8.0),
            [("fizz", 2.0), ("sparks", 2.0)]
        );
        let mut runtime = crate::scene_sim::simulation(&scene).unwrap();
        let hit = glam::DVec3::new(500.0, 32.0, 500.0);
        runtime.breaker.dig(hit, 2.0, 6.0, 40);
        for change in runtime.breaker.fallen(true) {
            change.apply(&mut runtime.sim.world);
        }
        let gas_types = runtime.sim.world.resource::<voxel_sim::gas::GasKinds>();
        let mut emitted: Vec<_> = runtime
            .sim
            .world
            .read::<voxel_sim::gas::GasVolume>()
            .iter()
            .map(|(_, gas)| gas_types.names[gas.kind as usize].as_str())
            .collect();
        emitted.sort_unstable();
        assert_eq!(emitted, ["mist", "powder"]);
        drop(gas_types);
        assert!(crate::scene_sim::pour(&mut runtime.sim.world, hit, 1.0).unwrap() > 0.0);

        let mut effects = voxel_engine::effects::Effects::default();
        for name in ["rubble earth", "chips oak", "chunks stone", "debris stone"] {
            effects
                .particle_effects
                .push(voxel_engine::effects::ParticleEffect {
                    name: name.into(),
                    ..Default::default()
                });
        }
        let fragment = crate::scene_sim::Thrown {
            at: [0.0; 3],
            radius: 4.0,
            colour: [0.25; 3],
            voxels: 1000,
        };
        let mut bursts = Vec::new();
        crate::scene_sim::throw_rubble(&tools.dig, &effects, &[fragment], |id, _, _| {
            bursts.push(id)
        });
        assert_eq!(bursts, [1, 2]);

        let wrong = yard(Some(r#"(pour: "stone")"#));
        assert!(ViewerTools::read(&wrong)
            .unwrap()
            .check_pour(&wrong, Some(4))
            .unwrap_err()
            .to_string()
            .contains("sheets use \"water\""));
        let mut runtime = crate::scene_sim::simulation(&wrong).unwrap();
        assert!(crate::scene_sim::pour(&mut runtime.sim.world, hit, 1.0).is_err());
        let sheets = runtime.sim.world.resource::<voxel_sim::sheet::Sheeted>();
        assert_eq!((sheets.material, sheets.sheets.poured), (4, 0.0));
        let absent = yard(Some(r#"(pour: "glass")"#));
        assert!(ViewerTools::read(&absent)
            .unwrap()
            .check_pour(&absent, Some(4))
            .unwrap_err()
            .to_string()
            .contains("no material \"glass\""));
        let legacy = yard(None);
        let tools = ViewerTools::read(&legacy).unwrap();
        assert!(tools.check_pour(&legacy, Some(4)).is_ok());
        assert!(tools.build_material(&legacy).is_err());
        assert_eq!(
            crate::scene_sim::dig_throws(&tools.dig, 8.0),
            [("blast flash", 2.0), ("blast fire", 2.0)]
        );
    }
}
