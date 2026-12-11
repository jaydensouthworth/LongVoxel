//! The alpine test scene, as registered code: what its scene file names.
//!
//! `assets/scenes/alpine/alpine.scene.ron` asks for one layer, made by
//! "alpine:scene"; that layer's one row of voxels names the generator
//! "alpine:stack". Their bodies are the lines `main()` had, moved as they
//! were: the choice of source by the same three flags, the far source,
//! the search for where to start, the effects and the tour (handed over
//! whole: nothing of them is a row yet), and the two texts its worlds
//! were cached under, so that the worlds in the cache are still found.
//!
//! Each of these becomes rows of the scene's own files in its turn, and
//! this file the scene's own crate (docs/design/scene-and-entities.md).

use anyhow::{anyhow, Result};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use voxel_engine::alpine::AlpineSource;
use voxel_engine::source::VoxelSource;
use voxel_engine::VOXEL_SIZE_M;
use voxel_scene::file::raw_of;
use voxel_scene::kinds::{Air, FarDef, LayerDef, LayerIs, RoleDef, Rot, Spawn, Sun, Transform, View, WorldDef, SHEET_LIQUID};
use voxel_scene::{sim, Build, CodeInfo, Ground, Layer, LayerRef, MadeLayer, Prebuilt, RawValue, Record, Registry, Role, Stage, TagAsk, Terrain, Tree};
use voxel_sim::data::PhysicsDefs;

const FAR_VOXEL_M: f64 = 16.0;
const FAR_DEPTH: u32 = 9;

/// The maker of the scene's layer, and the generator of its voxels.
pub const MAKER: &str = "alpine:scene";
const STACK: &str = "alpine:stack";

/// What "alpine:scene" is asked with.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct SceneAsk {
    pub seed: i32,
    pub depth: u32,
    /// The scene's ground alone, without what is placed over it.
    pub no_placed: bool,
    /// The forest as the scene's own source draws it, stand-ins and all.
    pub scene_forest: bool,
    /// Placed boulders, and no forest.
    pub no_forest: bool,
}

impl Default for SceneAsk {
    fn default() -> Self {
        Self { seed: 1337, depth: 10, no_placed: false, scene_forest: false, no_forest: false }
    }
}

/// What "alpine:stack" is asked with: the scene's, less what is the
/// world row's to say.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
struct StackAsk {
    seed: i32,
    no_placed: bool,
    scene_forest: bool,
    no_forest: bool,
}

impl Default for StackAsk {
    fn default() -> Self {
        let scene = SceneAsk::default();
        Self { seed: scene.seed, no_placed: false, scene_forest: false, no_forest: false }
    }
}

/// Where the scene's physical definitions are read from when the scene is
/// made (`physics_from`): the project's own file, if whoever opens the
/// scene has said where the project is.
static PHYSICS: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// The scene's physical definitions are the project's `assets/physics.ron`
/// from now on: read each time the scene is made, so that a change to the
/// file is a start away and not a build. (Said once, before the scene is
/// read; a maker is plain code and is told nothing of the project.)
pub fn physics_from(project_root: &std::path::Path) {
    let _ = PHYSICS.set(project_root.join("assets/physics.ron"));
}

pub fn register(reg: &mut Registry) {
    reg.pack(
        "alpine",
        CodeInfo {
            version: 1,
            // (the scene's code is still the engine's, and in the engine's own fingerprint)
            fingerprint: voxel_engine::cache::content_fingerprint(),
            legacy_cache_tag: Some(cache_tag),
        },
    );
    reg.maker(MAKER, scene);
    reg.generator::<StackAsk>(STACK, stack);
}

/// The scene's layer as its maker is to make it for these flags: what the
/// command line puts in the place of the one the scene's file asks for.
/// (A seed or a depth not said is the maker's own, which is the file's.)
pub fn made(seed: Option<i32>, depth: Option<u32>, no_placed: bool, scene_forest: bool, no_forest: bool) -> Result<LayerRef> {
    let own = SceneAsk::default();
    let ask = SceneAsk { seed: seed.unwrap_or(own.seed), depth: depth.unwrap_or(own.depth), no_placed, scene_forest, no_forest };
    Ok(LayerRef::Made { by: MAKER.into(), with: raw_of(&ask)? })
}

/// The scene's ground, asked for its height.
struct Heights(Arc<AlpineSource>);

impl Terrain for Heights {
    fn height_m(&self, x: f64, z: f64, step_m: f64) -> f64 {
        self.0.height_m(x, z, step_m).0
    }
}

/// "alpine:scene": the whole scene but its voxels, which it names.
fn scene(with: &RawValue, build: &Build) -> Result<MadeLayer> {
    let ask: SceneAsk = with.into_rust().map_err(|e| anyhow!("{MAKER}: {} in {}", e.code, with.get_ron()))?;
    let near_src = Arc::new(AlpineSource::new(ask.seed as u64));
    let size_vox = 4i64.pow(ask.depth);
    let world_m = size_vox as f32 * VOXEL_SIZE_M;
    // (where the world is to be built around, when that is said, is where
    // this scene starts: its storm and its tour stand from there)
    let pos = build.anchor.map(Vec3::from).unwrap_or_else(|| {
        // spawn above the most forested spot near world center: the test
        // scene must start where the stress content is
        let c = world_m as f64 * 0.5;
        let mut best = (c, c, f64::MIN);
        for dz in -14..=14 {
            for dx in -14..=14 {
                let (x, z) = (c + dx as f64 * 220.0, c + dz as f64 * 220.0);
                let h = near_src.height_m(x, z, 2.0).0;
                let d = near_src.forest_density(x, z, h);
                let score = d * 3.0 - (h - 1350.0).abs() / 1500.0;
                if score > best.2 {
                    best = (x, z, score);
                }
            }
        }
        let y = near_src.height_m(best.0, best.1, 0.1).0 as f32 + 24.0;
        log::info!("auto spawn: {:.0},{:.0},{:.0}", best.0, y, best.1);
        Vec3::new(best.0 as f32, y, best.1 as f32)
    });
    // what the scene has besides voxels: placed from its spawn point
    let effects = voxel_engine::alpine_effects::alpine_effects(
        &near_src,
        [pos.x as f64, pos.y as f64, pos.z as f64],
    );
    // the scene's guided tour
    let tour = voxel_engine::alpine_effects::alpine_tour(
        &near_src,
        [pos.x as f64, pos.y as f64, pos.z as f64],
    );

    let mut layer = Layer::new("alpine/made", Role::Layer);
    // The windows the engine looks through: the detailed tree, and the
    // same terrain at 16 m voxels over 4194 km, the detailed one centred
    // inside it.
    layer.define(
        "world",
        "main",
        &WorldDef {
            voxel_m: VOXEL_SIZE_M as f64,
            depth: ask.depth,
            // (as alpine_place.rs has them: the stack below is built by
            // that file's own calls and reads neither from here yet)
            block: voxel_engine::alpine::INST_VOX,
            place_seed: 0x51A6,
            far: Some(FarDef { voxel_m: FAR_VOXEL_M, depth: FAR_DEPTH }),
            bounds: None,
        },
    )?;
    let stack = StackAsk { seed: ask.seed, no_placed: ask.no_placed, scene_forest: ask.scene_forest, no_forest: ask.no_forest };
    layer.define("layer", "stack", &LayerDef { is: LayerIs::Generator { kind: STACK.into(), with: raw_of(&stack)? } })?;
    // (the sun and the view as the command line had them when it said
    // nothing; the air is the engine's)
    layer.entities = vec![
        Record::new("sun", "sun").with(&Sun { azimuth_deg: 125.0, elevation_deg: 34.0, ..Sun::default() })?,
        Record::new("air", "air").with(&Air::default())?,
        Record::new("spawn", "spawn")
            .with(&Transform { at: [pos.x as f64, pos.y as f64, pos.z as f64], rot: Rot::YawPitch(180.0, -6.0), scale: 1.0 })?
            .with(&View { fov_deg: 60.0, exposure: 1.0 })?
            .with(&Spawn {})?,
    ];
    // The scene's simulation: every part the engine has, run as the
    // scene's physical definitions say (assets/physics.ron), which are
    // handed over whole for what its materials are to a body and its
    // kinds of body, of soft thing and of gas. Rubble is ground again as
    // it has been here: a second after it comes to rest, eight pieces a
    // step.
    //
    // (The project's file, where the project has been said -
    // `physics_from` - and the copy of it compiled into voxel-sim where
    // it has not, or where the file is not to be found: as every run
    // read it before scenes were files, from the directory it was started
    // in. Until its tables are rows of the scene's own files.)
    let physics = match PHYSICS.get() {
        Some(file) if file.is_file() => PhysicsDefs::parse(
            &std::fs::read_to_string(file).map_err(|e| anyhow!("{}: {e}", file.display()))?,
        )
        .map_err(|e| anyhow!("{}: {e}", file.display()))?,
        _ => PhysicsDefs::parse(voxel_sim::data::BUILTIN)?,
    };
    layer.define(sim::TABLE, "physics", &sim::Physics { tick_hz: physics.tick_hz, substeps: physics.substeps, gravity: physics.gravity })?;
    layer.define(sim::TABLE, "soft", &sim::Soft {})?;
    layer.define(sim::TABLE, "gases", &sim::Gases { steps_hz: physics.gas_steps_hz })?;
    layer.define(sim::TABLE, "rubble", &sim::Rubble { after_s: 1.0, most_a_step: 8 })?;
    layer.define(
        sim::TABLE,
        "liquids",
        &sim::Liquids { steps_hz: physics.liquids.steps_hz, most_a_step: physics.liquids.most_a_step, most_made: physics.liquids.most_made },
    )?;
    layer.define(sim::TABLE, "sheets", &sim::Sheets {})?;
    // (what lies in sheets is the lake's own water)
    layer.define("role", SHEET_LIQUID, &RoleDef { material: "water".into() })?;
    Ok(MadeLayer {
        layer,
        built: Prebuilt {
            materials: Some(voxel_engine::alpine::materials()),
            effects: Some(effects),
            physics: Some(physics),
            // (the source itself: what the tests that are this scene's own
            // ask their heights, their forest and their lake of)
            content: vec![near_src, Arc::new(tour)],
        },
    })
}

/// "alpine:stack": the scene's voxels, for the detailed tree or the far.
fn stack(ask: &StackAsk, tree: &Tree, build: &Build) -> Result<Ground> {
    if tree.far {
        // Far field: the same terrain at the far tree's voxels, standing
        // where that tree does.
        let far_src = Arc::new(
            AlpineSource::with_voxel_size(ask.seed as u64, tree.voxel_m)
                .with_origin_offset(tree.origin_m[0], tree.origin_m[2]),
        );
        return Ok(Ground { source: far_src, terrain: None });
    }
    // (the source the scene's maker made, where there is one: it and this
    // row are written from one seed)
    let near_src = build.content::<AlpineSource>().unwrap_or_else(|| Arc::new(AlpineSource::new(ask.seed as u64)));
    // The near world: the scene's ground alone, with everything that
    // stands on it - its forest, its boulders - placed through the
    // engine's placement layer, which makes every coarser view of them.
    // (`scene_forest`: the forest as the scene's own source draws it,
    // stand-ins and all, to compare; `no_placed`: that, and nothing
    // placed. The far tree, beyond the near one's 32 km, is still the
    // scene's own.)
    let scene_src: Arc<dyn VoxelSource + Send + Sync> = if ask.no_placed {
        near_src.clone()
    } else if !ask.scene_forest {
        Arc::new(voxel_engine::alpine_place::compose_all(ask.seed as u64, !ask.no_forest))
    } else {
        Arc::new(voxel_engine::alpine_place::compose(near_src.clone()))
    };
    Ok(Ground { source: scene_src, terrain: Some(Arc::new(Heights(near_src))) })
}

/// What this scene's worlds were asked for under before scenes were
/// files: the text is the cache's key, and is not to change by a letter
/// while those worlds are to be found.
fn cache_tag(stage: &Stage, ask: &TagAsk) -> Option<String> {
    let world = stage.world().ok()?;
    let (_, kind, with) = stage.generator().ok()?;
    if kind != STACK {
        return None;
    }
    let stack: StackAsk = with.into_rust().ok()?;
    let (angle, pos) = (ask.gen_angle, Vec3::from(ask.anchor));
    Some(if ask.far {
        format!(
            "alpine|far|seed={}|gen={:.6}|pos={:.1},{:.1},{:.1}|off={:.0}",
            stack.seed, angle, pos.x, pos.y, pos.z, ask.far_offset
        )
    } else {
        format!(
            "alpine|near|seed={}|depth={}|gen={:.6}|pos={:.1},{:.1},{:.1}{}",
            stack.seed, world.depth, angle, pos.x, pos.y, pos.z,
            if stack.no_placed {
                "|scene alone"
            } else if stack.scene_forest {
                "|scene forest"
            } else if stack.no_forest {
                "|placed, no forest"
            } else {
                "|placed"
            }
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use voxel_engine::alpine_effects::TourStop;
    use voxel_engine::atmosphere::Environment;
    use voxel_scene::{OpenOptions, Overrides, Project, Scene};

    fn open(over: &Overrides) -> Scene {
        let mut reg = Registry::core();
        register(&mut reg);
        let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
        Scene::read(&project.scene("alpine"), &reg, over).unwrap()
    }

    /// Where the scene starts, as main() found it (its lines, as they
    /// were).
    fn spawn_as_it_was(near_src: &AlpineSource, depth: u32) -> Vec3 {
        let size_vox = 4i64.pow(depth);
        let world_m = size_vox as f32 * VOXEL_SIZE_M;
        let c = world_m as f64 * 0.5;
        let mut best = (c, c, f64::MIN);
        for dz in -14..=14 {
            for dx in -14..=14 {
                let (x, z) = (c + dx as f64 * 220.0, c + dz as f64 * 220.0);
                let h = near_src.height_m(x, z, 2.0).0;
                let d = near_src.forest_density(x, z, h);
                let score = d * 3.0 - (h - 1350.0).abs() / 1500.0;
                if score > best.2 {
                    best = (x, z, score);
                }
            }
        }
        let y = near_src.height_m(best.0, best.1, 0.1).0 as f32 + 24.0;
        Vec3::new(best.0 as f32, y, best.1 as f32)
    }

    /// The scene opened from its file against the calls main() made
    /// itself: the material table, the effects, the tour and where it
    /// starts, bit for bit; and the sun, the air and the view the command
    /// line had when it said nothing.
    #[test]
    fn the_file_opens_as_what_the_calls_made() {
        let scene = open(&Overrides::default());
        assert!(scene.notes().is_empty(), "{:?}", scene.notes());
        assert_eq!(scene.name(), "alpine");

        let near_src = AlpineSource::new(1337);
        let registry = voxel_engine::alpine::materials();
        let pos = spawn_as_it_was(&near_src, 10);
        let effects = voxel_engine::alpine_effects::alpine_effects(&near_src, [pos.x as f64, pos.y as f64, pos.z as f64]);
        let tour = voxel_engine::alpine_effects::alpine_tour(&near_src, [pos.x as f64, pos.y as f64, pos.z as f64]);

        assert_eq!(scene.materials().gpu_bytes(), registry.gpu_bytes());
        assert_eq!(scene.materials().len(), registry.len());
        for id in 0..registry.len() as u8 {
            assert_eq!(scene.materials().name(id), registry.name(id));
        }
        assert_eq!(format!("{:?}", scene.effects()), format!("{effects:?}"));
        assert_eq!(format!("{:?}", scene.content::<Vec<TourStop>>().unwrap()), format!("{tour:?}"));
        assert_eq!(scene.anchor().map(f32::to_bits), pos.to_array().map(f32::to_bits));
        assert_eq!(scene.start().at.map(f64::to_bits), [pos.x as f64, pos.y as f64, pos.z as f64].map(f64::to_bits));
        assert_eq!([scene.start().yaw_deg, scene.start().pitch_deg, scene.start().fov_deg].map(f32::to_bits), [180.0f32, -6.0, 60.0].map(f32::to_bits));

        let (env, mut was) = (scene.env(), Environment::with_sun_angles(125.0, 34.0));
        was.exposure = 1.0;
        let bits = |e: &Environment| [e.sun_dir.x, e.sun_dir.y, e.sun_dir.z, e.sun_radius, e.sun_intensity, e.haze, e.haze_height, e.exposure].map(f32::to_bits);
        assert_eq!(bits(&env), bits(&was));

        let frame = scene.frame();
        assert_eq!((frame.depth, frame.far.as_ref().map(|f| (f.voxel_m, f.depth)), frame.bounds), (10, Some((16.0, 9)), None));
        // the scene's own source is there for its own tests, and is the ground that answers
        let own = scene.content::<AlpineSource>().unwrap();
        let ground = scene.terrain().unwrap().unwrap();
        for step in [0.1, 1.0, 2.0] {
            let (x, z) = (pos.x as f64 + 37.0, pos.z as f64 - 11.0);
            assert_eq!(ground.height_m(x, z, step).to_bits(), near_src.height_m(x, z, step).0.to_bits());
            assert_eq!(own.height_m(x, z, step).0.to_bits(), near_src.height_m(x, z, step).0.to_bits());
        }
    }

    /// The scene's simulation against the one main() and scene_sim.rs
    /// built by hand at every place that simulated (their lines, as they
    /// were): what each material is to a body, the kinds of body, of
    /// soft thing and of gas, how each part runs - and a heap of bodies
    /// let fall in each comes to lie in the same places, to the bit.
    #[test]
    fn its_simulation_is_the_one_that_was_built_by_hand() {
        use voxel_engine::alpine::mat;
        use voxel_sim::app::Time;
        use voxel_sim::data::{BodyLibrary, LiquidDefs};
        use voxel_sim::physics::{Matters, PhysicsConfig, Pose};
        use voxel_sim::voxels::WorldVoxels;
        let scene = open(&Overrides::default());
        assert_eq!(scene.sim_parts(), ["physics", "soft", "gases", "rubble", "liquids", "sheets"]);
        // the materials main() and the viewer named by their constants
        assert_eq!(
            [scene.material("rock"), scene.material("dirt"), scene.material("bark"), scene.role(SHEET_LIQUID)],
            [Some(mat::ROCK), Some(mat::DIRT), Some(mat::BARK), Some(mat::WATER)]
        );
        let voxel_scene::Simulation { sim: mut now, library, settled } = scene.simulation().unwrap();

        // scene_sim::build, as it was (the file it read: assets/physics.ron,
        // which is the copy compiled in) ...
        let (registry, edits) = (voxel_engine::alpine::materials(), scene.voxels().unwrap());
        let defs = PhysicsDefs::parse(voxel_sim::data::BUILTIN).unwrap();
        let mut was = defs.into_sim(&registry, edits.clone());
        let library_was = was.world.resource::<BodyLibrary>().clone();
        // ... and scene_sim::settling
        let changed = Arc::new(std::sync::Mutex::new(Vec::new()));
        was.world.resource_mut::<voxel_sim::voxels::WorldVoxels>().edits = Some(edits.clone());
        was.add_plugin(voxel_sim::rubble::RubblePlugin(voxel_sim::rubble::Settling {
            edits: edits.clone(),
            after_s: 1.0,
            most: 8,
            changed: changed.clone(),
            writing: Default::default(),
            settled: Default::default(),
            stranded: Default::default(),
        }));
        let liquids = *was.world.resource::<voxel_sim::data::LiquidDefs>();
        let mut flow = liquids.flow(edits.clone());
        flow.changed = changed.clone();
        was.add_plugin(voxel_sim::fluid::FlowPlugin(flow));
        was.add_plugin(voxel_sim::sheet::SheetPlugin(voxel_sim::sheet::SheetConfig::default()));

        // What is in each, resource by resource.
        let said = |sim: &voxel_sim::app::Sim| {
            let w = &sim.world;
            let flow = w.resource::<voxel_sim::fluid::Flow>();
            let rubble = w.resource::<voxel_sim::rubble::Settling>();
            let sheets = w.resource::<voxel_sim::sheet::Sheeted>();
            [
                format!("{:08x}", w.resource::<Time>().dt.to_bits()),
                format!("{:?}", *w.resource::<PhysicsConfig>()),
                format!("{:?}", w.resource::<Matters>().0),
                format!("{:?} {}", w.resource::<WorldVoxels>().phases(), w.resource::<WorldVoxels>().edits.is_some()),
                format!("{:?}", *w.resource::<voxel_sim::gas::GasKinds>()),
                format!("{:?}", *w.resource::<LiquidDefs>()),
                format!("{} {} {}", flow.hz, flow.most, flow.most_made),
                format!("{} {}", rubble.after_s, rubble.most),
                format!("{} {}", sheets.material, sheets.cell_vox),
            ]
        };
        assert_eq!(said(&now), said(&was));
        assert_eq!(now.world.resource::<voxel_sim::sheet::Sheeted>().material, mat::WATER);
        // (the boxes of world each changes are left where its caller is handed)
        assert!(Arc::ptr_eq(&now.world.resource::<voxel_sim::rubble::Settling>().changed, &settled));
        assert!(Arc::ptr_eq(&now.world.resource::<voxel_sim::fluid::Flow>().changed, &settled));
        let kinds = |lib: &BodyLibrary| {
            let mut names: Vec<(&String, &u32)> = lib.by_name.iter().collect();
            names.sort();
            let models: Vec<String> = lib
                .models
                .iter()
                .map(|m| format!("{} {:?} {:?} {:08x} {:?} {:?} {}", m.cell, m.dims, m.mats, m.mass.to_bits(), m.com, m.inv_inertia, m.rubble))
                .collect();
            let mut soft: Vec<String> = lib.soft.iter().map(|(name, (kind, model))| format!("{name} {kind:?} {model}")).collect();
            soft.sort();
            format!("{names:?} {models:?} {soft:?}")
        };
        assert_eq!(kinds(&library), kinds(&library_was));
        assert_eq!(kinds(&now.world.resource::<BodyLibrary>()), kinds(&library_was));
        assert_eq!(library.models.len(), 8);

        // And stepped: three of every kind of body let fall onto the
        // hillside where the scene starts, four seconds of both.
        let start = scene.start().at;
        let ground = scene.terrain().unwrap().unwrap().height_m(start[0] + 9.0, start[2] + 4.0, 0.1);
        let at = glam::DVec3::new(start[0] + 9.0, ground + 3.0, start[2] + 4.0);
        for sim in [&mut now, &mut was] {
            crate::scene_sim::drop_heap(&mut sim.world, 24, at);
            for _ in 0..240 {
                sim.step();
            }
        }
        let lie = |sim: &voxel_sim::app::Sim| -> Vec<[u64; 3]> { sim.world.read::<Pose>().iter().map(|(_, p)| p.pos.to_array().map(f64::to_bits)).collect() };
        assert_eq!(lie(&now).len(), 24);
        assert_eq!(lie(&now), lie(&was));
    }

    /// `--sun-az`, `--sun-el`, `--haze` and `--exposure`, as main() hands
    /// them over (a float as Rust writes it, on whichever entity carries
    /// the kind), against what main() made of them itself.
    #[test]
    fn the_sun_and_the_air_are_set_as_the_command_line_set_them() {
        for (sun_az, sun_el, haze, exposure) in [(200.0f32, 20.0f32, 3.0e-5f32, 1.3f32), (-45.5, 89.9, 1.0e-7, 0.05), (359.999, 0.1, 0.0, 16.0)] {
            let said = |carrier: &str, kind: &str, field: &str, v: f32| (carrier.to_string(), kind.to_string(), field.to_string(), format!("{v:?}"));
            let over = Overrides {
                set: vec![
                    said("?Sun", "Sun", "azimuth_deg", sun_az),
                    said("?Sun", "Sun", "elevation_deg", sun_el),
                    said("?Air", "Air", "haze", haze),
                    said("?Spawn", "View", "exposure", exposure),
                ],
                ..Default::default()
            };
            let scene = open(&over);
            assert!(scene.notes().is_empty(), "{:?}", scene.notes());
            // main()'s lines, as they were
            let mut env = Environment::with_sun_angles(sun_az, sun_el);
            env.haze = haze;
            env.exposure = exposure;
            let bits = |e: &Environment| [e.sun_dir.x, e.sun_dir.y, e.sun_dir.z, e.sun_radius, e.sun_intensity, e.haze, e.haze_height, e.exposure].map(f32::to_bits);
            assert_eq!(bits(&scene.env()), bits(&env), "{sun_az} {sun_el} {haze} {exposure}");
        }
    }

    /// The scene's worlds are looked for in the files, and under the
    /// keys, that main() looked for them in: its two texts as they were,
    /// for the scene as its file has it and for what each flag makes of
    /// it.
    #[test]
    fn its_worlds_are_asked_for_as_they_were_cached() {
        let gen_angle = (2.0 * (60f32.to_radians() * 0.5).tan() / 1440.0 * 1.0) as f64;
        let opt = |quick: Option<f64>| OpenOptions { cache_dir: PathBuf::from("unused"), gen_angle, quick };
        // (seed, depth, --pos, --no-placed, --scene-forest, --no-forest)
        let cases: [(Option<i32>, Option<u32>, Option<Vec3>, bool, bool, bool); 8] = [
            (None, None, None, false, false, false),
            (None, None, None, true, false, false),
            (None, None, None, false, true, false),
            (None, None, None, false, false, true),
            // (the first of the three that is set is the one that counts)
            (None, None, None, true, true, true),
            (None, None, Some(Vec3::new(31000.5, 1500.25, 29000.0)), false, false, false),
            (Some(-7), Some(9), None, false, false, true),
            (Some(42), None, Some(Vec3::new(100.0, 2000.0, 64000.04)), false, true, false),
        ];
        for (seed, depth, said_pos, no_placed, scene_forest, no_forest) in cases {
            let mut over = Overrides { anchor: said_pos.map(|p| p.to_array()), ..Default::default() };
            if seed.is_some() || depth.is_some() || no_placed || scene_forest || no_forest {
                over.replace.push((MAKER.into(), made(seed, depth, no_placed, scene_forest, no_forest).unwrap()));
            }
            let scene = open(&over);
            assert!(scene.notes().is_empty(), "{:?}", scene.notes());
            // Where its trees are built (`Scene::corners`): at the
            // world's origin for a start within reach of a window there
            // - every one of these that says no place: the scene's own
            // start, whose worlds are the ones that were cached - and,
            // for a place said beyond that, at the corner a window that
            // followed the camera there would stand at, which the tag
            // then says.
            let corners = scene.corners();
            match said_pos {
                None if depth.is_none() => assert_eq!(corners, [[0; 3]; 2], "seed {seed:?}"),
                // (a world asked for a quarter as wide has shift cells of
                // 1,024 m, and seed -7's start is more than three
                // quarters of one from its middle on x and on z)
                None => assert_eq!(corners, [[16384, 0, -16384], [0; 3]], "seed {seed:?}, depth {depth:?}"),
                // (0.92 of a shift cell north of the window's middle: a cell north)
                Some(p) if p.z == 29000.0 => assert_eq!(corners, [[0, 0, -65536], [0; 3]]),
                // (eight cells west and eight south of it, nearly)
                Some(_) => assert_eq!(corners, [[-8 * 65536, 0, 8 * 65536], [0; 3]]),
            }
            let at = |tree: usize, asked: String| match corners[tree] {
                [0, 0, 0] => asked,
                c => format!("{asked} corner {},{},{}", c[0], c[1], c[2]),
            };

            // main()'s lines, as they were
            let (seed, depth) = (seed.unwrap_or(1337), depth.unwrap_or(10));
            let pos = said_pos.unwrap_or_else(|| spawn_as_it_was(&AlpineSource::new(seed as u64), depth));
            let world_m = 4i64.pow(depth) as f32 * VOXEL_SIZE_M;
            let near_asked = |angle: f64| {
                format!(
                    "alpine|near|seed={}|depth={}|gen={:.6}|pos={:.1},{:.1},{:.1}{}",
                    seed, depth, angle, pos.x, pos.y, pos.z,
                    if no_placed {
                        "|scene alone"
                    } else if scene_forest {
                        "|scene forest"
                    } else if no_forest {
                        "|placed, no forest"
                    } else {
                        "|placed"
                    }
                )
            };
            let far_offset: f64 = (4_194_304.0 - world_m as f64) / 2.0 / FAR_VOXEL_M;
            let far_asked = |angle: f64| {
                format!(
                    "alpine|far|seed={}|gen={:.6}|pos={:.1},{:.1},{:.1}|off={:.0}",
                    seed, angle, pos.x, pos.y, pos.z, far_offset
                )
            };
            for angle in [gen_angle, gen_angle * 4.0] {
                let was = |what: &str, asked: String| (voxel_engine::cache::slot_path(what, &asked), voxel_engine::cache::content_key(&asked));
                assert_eq!(scene.cache_file(&opt(None), "near", angle), was("near", at(0, near_asked(angle))), "{}", near_asked(angle));
                assert_eq!(scene.cache_file(&opt(None), "far", angle), was("far", at(1, far_asked(angle))), "{}", far_asked(angle));
            }
        }
    }
}
