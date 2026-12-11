//! Check the authored definitions against the original inputs before the
//! simulation clamps rates or converts shapes and materials into runtime data.
use std::collections::BTreeMap;
use std::path::Path;
use voxel_scene::kinds::{material_table, BodyDef, GasDef, MaterialDef, SoftDef};
use voxel_scene::{sim, Layer, Part};
use voxel_sim::data::{LiquidDefs, MatterDef, PhysicsDefs};

fn layer(path: &str) -> Layer {
    Layer::read(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets")
            .join(path),
    )
    .unwrap()
}

fn kinds<P: Part, T>(layer: &Layer, convert: fn(&P) -> T) -> BTreeMap<String, T> {
    layer
        .defs
        .get(P::NAME)
        .unwrap()
        .iter()
        .map(|(name, fields)| (name.to_owned(), convert(&fields.to::<P>().unwrap())))
        .collect()
}

#[test]
fn alpine_material_ids_and_gpu_bytes_match_the_generator() {
    let materials = layer("scenes/alpine/materials.defs.ron");
    let actual = material_table(materials.defs.get("material").unwrap()).unwrap();
    let expected = alpine::terrain::materials();
    assert_eq!(actual.gpu_bytes(), expected.gpu_bytes());
    for id in 0..expected.len() {
        assert_eq!(actual.name(id as u8), expected.name(id as u8));
    }
}

#[test]
fn alpine_physics_definitions_match_the_source_file() {
    let scene = layer("scenes/alpine/alpine.scene.ron");
    let materials = layer("scenes/alpine/materials.defs.ron");
    let library = layer("lib/kinds.defs.ron");
    let parts = scene.defs.get(sim::TABLE).unwrap();
    let physics: sim::Physics = parts.get("physics").unwrap().to().unwrap();
    let liquids: sim::Liquids = parts.get("liquids").unwrap().to().unwrap();
    let gases: sim::Gases = parts.get("gases").unwrap().to().unwrap();
    let matters = materials
        .defs
        .get("material")
        .unwrap()
        .iter()
        .filter_map(|(name, fields)| {
            let matter = fields.to::<MaterialDef>().unwrap().matter?.matter();
            Some((
                name.to_owned(),
                MatterDef {
                    phase: matter.phase,
                    density: matter.density,
                    friction: matter.friction,
                    restitution: matter.restitution,
                },
            ))
        })
        .collect();
    let actual = PhysicsDefs {
        tick_hz: physics.tick_hz,
        substeps: physics.substeps,
        gravity: physics.gravity,
        gas_steps_hz: gases.steps_hz,
        liquids: LiquidDefs {
            steps_hz: liquids.steps_hz,
            most_a_step: liquids.most_a_step,
            most_made: liquids.most_made,
        },
        materials: matters,
        bodies: kinds(&library, BodyDef::def),
        soft: kinds(&library, SoftDef::def),
        gases: kinds(&library, GasDef::kind),
    };
    let expected = PhysicsDefs::parse(alpine::SAMPLE_PHYSICS).unwrap();
    let registry = alpine::terrain::materials();
    for name in expected.materials.keys() {
        assert!((1..registry.len()).any(|id| registry.name(id as u8) == name), "no material {name}");
    }
    assert_eq!(format!("{actual:#?}"), format!("{expected:#?}"));
}
