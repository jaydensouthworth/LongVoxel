use std::path::Path;
use std::sync::Arc;
use voxel_scene::{kinds::SHEET_LIQUID, Overrides, Project, Registry, Scene};
use voxel_sim::data::PhysicsDefs;

/// The scene's simulation against the one main() and scene_sim.rs
/// built by hand at every place that simulated (their lines, as they
/// were): what each material is to a body, the kinds of body, of
/// soft thing and of gas, how each part runs - and a heap of bodies
/// let fall in each comes to lie in the same places, to the bit.
#[test]
fn its_simulation_is_the_one_that_was_built_by_hand() {
    use alpine::terrain::mat;
    use voxel_sim::app::Time;
    use voxel_sim::data::{BodyLibrary, LiquidDefs};
    use voxel_sim::physics::{Matters, PhysicsConfig, Pose};
    use voxel_sim::voxels::WorldVoxels;
    let scene = {
        let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
        let mut reg = Registry::core();
        alpine::register(&mut reg);
        Scene::read(&project.scene("alpine"), &reg, &Overrides::default()).unwrap()
    };
    assert_eq!(scene.sim_parts(), ["physics", "soft", "gases", "rubble", "liquids", "sheets"]);
    // the materials main() and the viewer named by their constants
    assert_eq!(
        [scene.material("rock"), scene.material("dirt"), scene.material("bark"), scene.role(SHEET_LIQUID)],
        [Some(mat::ROCK), Some(mat::DIRT), Some(mat::BARK), Some(mat::WATER)]
    );
    let voxel_scene::Simulation { sim: mut now, library, settled, .. } = scene.simulation().unwrap();

    // scene_sim::build, as it was (the file it read: assets/physics.ron,
    // which is the copy compiled in) ...
    let (registry, edits) = (alpine::terrain::materials(), scene.voxels().unwrap());
    let defs = PhysicsDefs::parse(alpine::SAMPLE_PHYSICS).unwrap();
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

#[test]
fn walking_climbs_a_natural_voxel_riser_on_alpine() {
    use glam::DVec3;
    use voxel_sim::character::{move_box, Character};
    let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
    let mut registry = Registry::core();
    alpine::register(&mut registry);
    let scene = Scene::read(&project.scene("alpine"), &registry, &Overrides::default()).unwrap();
    let terrain = scene.terrain().unwrap().unwrap();
    let (mut world, gravity) = scene.character_world().unwrap();
    let (x, z) = (30112.054, 30774.);
    let high = DVec3::new(x, terrain.height_m(x, z, 0.0625) + 4., z);
    let mut player = Character::from_eye(high);
    let landing = move_box(&mut world, player.centre_m, player.half_m, -DVec3::Y * 16.).unwrap();
    assert!(landing.floor);
    player.centre_m = landing.centre_m;
    player.grounded = true;
    let mut disabled = player;
    disabled.max_step_m = 0.;
    let blocked = disabled.step(&mut world, DVec3::X * 4.5, false, gravity, 1./250.).unwrap();
    let climbed = player.step(&mut world, DVec3::X * 4.5, false, gravity, 1./250.).unwrap();
    assert!(blocked.blocked[0] && blocked.floor);
    assert!(climbed.floor && !climbed.blocked[0]);
    assert_eq!(climbed.centre_m.y - landing.centre_m.y, 0.0625);
    assert!((climbed.centre_m.x - x - 0.018).abs() < 1e-9);
}
