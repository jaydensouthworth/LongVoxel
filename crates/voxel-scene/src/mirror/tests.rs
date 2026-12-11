use super::*;
use crate::{Change, Fields, IdText, Layer, Overrides, Project, Record, Registry, Stack, Target};
use std::path::Path;
use voxel_sim::runner::SnapshotOut;

fn fixture(records: &[&str]) -> Scene {
    let reg = Registry::core();
    let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
    let mut layer = Layer::read(&project.scene("yard")).unwrap();
    layer.entities.retain(|r| ["sun", "start"].contains(&r.id.0.as_str()));
    layer.over = Default::default();
    layer.entities.extend(records.iter().map(|s| ron::from_str::<Record>(s).unwrap()));
    *layer.defs.entry("soft").entry("fabric") = ron::from_str(r#"(piece: "yard:crate")"#).unwrap();
    *layer.defs.entry("gas").entry("mist") = Fields::default();
    for subsystem in ["soft", "gases"] {
        *layer.defs.entry("sim").entry(subsystem) = Fields::default();
    }
    let over = Overrides::default();
    let stack = Stack::open_layer(layer, &reg, &over).unwrap();
    Scene::of(stack, &reg, &over).unwrap()
}

fn apply(mirror: &mut Mirror, scene: &Scene, sim: &mut Sim) {
    for c in mirror.sync(scene).unwrap() {
        c.apply(&mut sim.world);
    }
    sim.extract();
}

fn off(scene: &mut Scene, id: &str, off: bool) {
    scene.apply(Change::SetOff { target: Target::Entity(IdText(id.to_string())), off }).unwrap();
}

const CRATE: &str =
    r#"(id:"crate", parts:{"Transform":(at:(511.,36.,510.)), "Body":(kind:"yard:crate"), "Motion":(vel:(0.1,0.,0.))})"#;
const JOINT: &str = r#"(id:"link", parts:{"Joint":(kind:Spring(length:2., stiffness:900., damping:30.), a:"crate", on_a:(0.,0.375,0.), on_b:(511.,38.5,510.))})"#;
const WATER: &str = r#"(id:"water", parts:{"Transform":(at:(513.,32.,513.)), "Spring":(m3_s:1.0)})"#;
const GAS: &str =
    r#"(id:"gas", parts:{"Transform":(at:(511.,36.,510.)), "GasSource":(gas:"mist",m3_s:6.,radius_m:0.5,heat:0.2)})"#;

#[test]
fn duplicate_branch_remaps_internal_joint_endpoints_and_preserves_external_bodies() {
    let mut scene = fixture(&[
        r#"(id:"group")"#,
        CRATE,
        r#"(id:"outside",parts:{"Body":(kind:"yard:crate")})"#,
        r#"(id:"link",parent:Some("group"),parts:{"Joint":(kind:Spring(length:2.,stiffness:900.,damping:30.),a:"crate",b:Some("outside"))})"#,
    ]);
    scene.apply(Change::Reparent { id: IdText("crate".into()), parent: Some(IdText("group".into())) }).unwrap();
    let (copy, id) = scene.duplicate_branch(scene.id("group").unwrap()).unwrap();
    scene.apply(copy).unwrap();
    let stage = scene.stage();
    let children = stage.child_rows(stage.row(&scene.id_text(id).unwrap().0));
    let component = |kind: &str| *children.iter().find(|&&r| stage.entities()[r].parts.get(kind).is_some()).unwrap();
    let copy_joint = stage.part::<parts::Joint>(&stage.entities()[component("Joint")]).unwrap().unwrap();
    assert_eq!(copy_joint.a, stage.entities()[component("Body")].id);
    assert_ne!(copy_joint.a.0, "crate");
    assert_eq!(copy_joint.b.as_ref().unwrap().0, "outside");
}

#[test]
fn constraints_resolve_by_id_and_edits_preserve_playing_bodies() {
    let mut scene = fixture(&[JOINT, CRATE]);
    let crate::Simulation { mut sim, mut mirror, .. } = scene.simulation().unwrap();
    sim.extract();
    let crate_id = scene.id("crate").unwrap();
    let link_id = scene.id("link").unwrap();
    let body = sim.world.by_id(crate_id).unwrap();
    let link = sim.world.by_id(link_id).unwrap();
    assert_eq!(sim.world.get::<Constraint>(link).unwrap().a, body);
    assert_eq!(sim.world.get::<Velocity>(body).unwrap().lin.x, 0.1);
    assert_eq!(sim.world.resource::<SnapshotOut>().0.bodies[0].scene, crate_id.0);
    for _ in 0..60 {
        sim.step();
    }
    let y = sim.world.get::<Pose>(body).unwrap().pos.y;
    assert!(y > 32.5 && y < 36., "crate supported above ground at {y}");
    assert!(mirror.sync(&scene).unwrap().is_empty());
    off(&mut scene, "link", true);
    apply(&mut mirror, &scene, &mut sim);
    assert_eq!(sim.world.get::<Pose>(body).unwrap().pos.y, y);
    assert!(sim.world.by_id(link_id).is_none());
    off(&mut scene, "link", false);
    apply(&mut mirror, &scene, &mut sim);
    assert!(sim.world.get::<Constraint>(sim.world.by_id(link_id).unwrap()).is_some());
    off(&mut scene, "crate", true);
    apply(&mut mirror, &scene, &mut sim);
    assert!(sim.world.by_id(link_id).is_none());
    off(&mut scene, "crate", false);
    apply(&mut mirror, &scene, &mut sim);
    let body_again = sim.world.by_id(crate_id).unwrap();
    assert_ne!(body_again, body);
    assert_eq!(sim.world.get::<Constraint>(sim.world.by_id(link_id).unwrap()).unwrap().a, body_again);
}

#[test]
fn authored_sources_run_at_the_fixed_rate_and_stop_individually() {
    let mut scene = fixture(&[WATER, GAS]);
    let crate::Simulation { mut sim, mut mirror, .. } = scene.simulation().unwrap();
    sim.extract();
    assert!(sim.world.read::<voxel_sim::gas::GasVolume>().is_empty());
    for _ in 0..15 {
        sim.step();
    }
    assert!(!sim.world.read::<voxel_sim::gas::GasVolume>().is_empty());
    let before = sim.world.resource::<Sheeted>().sheets.volume();
    assert!((before - 15. * sim.dt() as f64).abs() < 0.002, "spring delivered {before} cubic metres");
    off(&mut scene, "water", true);
    apply(&mut mirror, &scene, &mut sim);
    assert!(sim.world.by_id(scene.id("gas").unwrap()).is_some());
    off(&mut scene, "gas", true);
    apply(&mut mirror, &scene, &mut sim);
    assert!(sim.world.read::<Emission>().is_empty());
    for _ in 0..15 {
        sim.step();
    }
    assert!((sim.world.resource::<Sheeted>().sheets.volume() - before).abs() < 0.002);
}

#[test]
fn soft_shapes_use_the_parent_transform_and_restore_saved_points_without_a_tick() {
    let mut scene = fixture(&[
        r#"(id:"parent",parts:{"Transform":(at:(510.,40.,510.),rot:Yaw(90.))})"#,
        r#"(id:"child",parent:Some("parent"),parts:{"Transform":(at:(1.,0.,0.)),"Soft":(kind:"fabric",make:Lump(blocks:(2,1,1)))})"#,
    ]);
    let crate::Simulation { mut sim, mut mirror, .. } = scene.simulation().unwrap();
    sim.extract();
    let id = scene.id("child").unwrap();
    let e = sim.world.by_id(id).unwrap();
    let initial: Vec<_> = sim.world.get::<SoftBody>(e).unwrap().points.iter().map(|p| p.pos).collect();
    assert!(initial[1].z > initial[0].z);
    assert!((initial[0].z - 511.0).abs() < 1e-5);
    let saved: Vec<_> = initial.iter().map(|p| (*p + DVec3::Y).to_array()).collect();
    let new = Soft { kind: "fabric".into(), make: Make::Lump { blocks: [2, 1, 1] }, points: saved.clone() };
    scene
        .apply(Change::SetPart {
            target: Target::Entity(IdText("child".into())),
            kind: "Soft".into(),
            fields: Some(Fields::of(&new).unwrap()),
        })
        .unwrap();
    apply(&mut mirror, &scene, &mut sim);
    let snapshot = sim.world.resource::<SnapshotOut>();
    assert_eq!(snapshot.0.step, 0);
    assert_eq!(snapshot.0.bodies.len(), 2);
    assert!(snapshot.0.bodies.iter().all(|p| p.scene == id.0 && p.cur.pos.y > 41.0 && p.cur.pos == p.prev.pos));
    assert_eq!(sim.world.get::<SoftBody>(e).unwrap().points[0].pos.to_array(), saved[0]);
}

#[test]
fn an_invalid_batch_keeps_the_previous_mirror() {
    let mut scene = fixture(&[CRATE]);
    let crate::Simulation { mut mirror, .. } = scene.simulation().unwrap();
    let fields = ron::from_str(r#"(kind:"missing")"#).unwrap();
    let change =
        Change::SetPart { target: Target::Entity(IdText("crate".into())), kind: "Body".into(), fields: Some(fields) };
    let undo = scene.apply(change).unwrap();
    assert!(mirror.sync(&scene).is_err());
    scene.apply(undo).unwrap();
    assert!(mirror.sync(&scene).unwrap().is_empty());
}

#[test]
fn a_registered_part_updates_on_edit_in_a_physics_only_scene() {
    #[derive(Clone, serde::Serialize, serde::Deserialize)]
    struct Gauge {
        reading: u32,
    }
    impl crate::Part for Gauge {
        const NAME: &'static str = "instrument:Gauge";
    }
    struct Reading(u32, [f64; 3], u32);
    let mut reg = Registry::core();
    reg.sim_part::<Gauge>(
        |world, id, gauge, at| {
            let e = world.by_id(id).unwrap();
            let calls = world.get::<Reading>(e).map_or(0, |r| r.2);
            world.insert(e, Reading(gauge.reading, at.at, calls + 1));
        },
        |world, id| {
            world.remove::<Reading>(world.by_id(id).unwrap());
        },
    );
    let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
    let mut layer = Layer::read(&project.scene("yard")).unwrap();
    layer.entities.retain(|r| ["sun", "start"].contains(&r.id.0.as_str()));
    layer.over = Default::default();
    layer.entities.push(ron::from_str(r#"(id:"rig", parts:{"Transform":(at:(505.,35.,505.))})"#).unwrap());
    layer.entities.push(ron::from_str(r#"(id:"meter", parent:Some("rig"), parts:{"Transform":(at:(1.,0.,0.)), "Body":(kind:"yard:crate"), "instrument:Gauge":(reading:9)})"#).unwrap());
    *layer.defs.entry("sim") = ron::from_str(r#"{"physics":()}"#).unwrap();
    let over = Overrides::default();
    let mut scene = Scene::of(Stack::open_layer(layer, &reg, &over).unwrap(), &reg, &over).unwrap();
    let crate::Simulation { mut sim, mut mirror, .. } = scene.simulation().unwrap();
    assert!(!sim.world.has_resource::<Sheeted>() && !sim.world.has_resource::<GasKinds>());
    assert!(sim.world.try_read::<Emission>().is_none());
    let id = scene.id("meter").unwrap();
    let e = sim.world.by_id(id).unwrap();
    for _ in 0..8 {
        sim.step();
        assert!(mirror.sync(&scene).unwrap().is_empty());
    }
    let value = |sim: &Sim| {
        let r = sim.world.get::<Reading>(e).unwrap();
        (r.0, r.1, r.2)
    };
    assert_eq!(value(&sim), (9, [506., 35., 505.], 1));
    let change = Change::SetPart {
        target: Target::Entity(IdText("rig".into())),
        kind: "Transform".into(),
        fields: Some(ron::from_str("(at:(510.,35.,505.))").unwrap()),
    };
    scene.apply(change).unwrap();
    apply(&mut mirror, &scene, &mut sim);
    assert_eq!(value(&sim), (9, [511., 35., 505.], 2));
    let change =
        Change::SetPart { target: Target::Entity(IdText("meter".into())), kind: Gauge::NAME.into(), fields: None };
    scene.apply(change).unwrap();
    apply(&mut mirror, &scene, &mut sim);
    assert!(sim.world.get::<Reading>(e).is_none());
    assert_eq!(sim.world.by_id(id), Some(e));
    assert!(sim.world.get::<RigidBody>(e).is_some());
}
