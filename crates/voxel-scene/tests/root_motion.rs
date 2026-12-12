//! Animation travel is an input to gameplay. Pose, picking, simulation
//! and rendering must not apply the same translation a second time.
use anyhow::Result;
use glam::{DQuat, DVec3, Quat};
use std::path::Path;
use voxel_scene::{
    animation::{Animations, MotionChannels as Axes, Playback, RootDelta, RootMotion},
    mesh::Poses,
    Layer, Overrides, Registry, Scene, Stack, WorldTransform,
};

const WALKER: &str = include_str!("../../../assets/scenes/walker/walker.scene.ron");
const COURIER: &str = include_str!("../../../assets/scenes/courier/courier.scene.ron");

fn scene(name: &str, text: &str) -> Result<Scene> {
    let registry = Registry::core();
    let over = Overrides::default();
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../assets/scenes/{name}/{name}.scene.ron"));
    let layer = Layer::parse(&path, text)?;
    Scene::of(
        Stack::open_layer(layer, &registry, &over)?,
        &registry,
        &over,
    )
}

fn route() -> String {
    WALKER
        .replace(
            r#"clips: {"march":"#,
            r#"clips: {
        "stride": (seconds:1.0,looping:true,tracks:{"torso":[
            (t:0.,offset:(0.,0.,0.)),(t:0.5,offset:(1.,0.16,0.)),(t:1.,offset:(2.,0.,0.))
        ]}),
        "run": (seconds:1.0,looping:true,tracks:{"torso":[
            (t:0.,offset:(9.,0.,0.)),(t:1.,offset:(13.,0.,0.))
        ]}),
        "turn": (seconds:1.0,looping:true,tracks:{"torso":[
            (t:0.,offset:(0.,0.,0.)),(t:1.,offset:(2.,0.,0.),rot:Yaw(90.))
        ]}),
        "march":"#,
        )
        .replace(
            r#""Animated": (rig: "worker", clip: "march", grounded: true)"#,
            r#""Animated": (rig:"worker",clip:"stride"), "RootMotion":(joint:"torso")"#,
        )
}

fn near(a: DVec3, b: DVec3) {
    assert!((a - b).length() < 1e-5, "{a:?} != {b:?}");
}

fn same(a: RootDelta, b: RootDelta) {
    near(a.translation, b.translation);
    assert!(
        a.rotation.dot(b.rotation).abs() > 1. - 1e-8,
        "{a:?} != {b:?}"
    );
}

#[test]
fn loop_seams_reverse_huge_seeks_and_a_stopped_foot() -> Result<()> {
    let mut a = scene("walker", &route())?.animations()?;
    let id = a.actors[0].id;
    assert_eq!(
        a.actors[0].root_motion().unwrap().channels,
        Axes::Horizontal
    );
    let mut pieces = vec![];
    let start = DVec3::new(-2e6, 50., 2e6);
    a.actors[0].root.at = start.to_array();
    near(a.root_delta(id, -0.5, 2.75)?.translation, DVec3::X * 6.5);
    near(a.root_delta(id, 0.75, 1.)?.translation, DVec3::X * 0.5);
    near(a.root_delta(id, 1., 1.25)?.translation, DVec3::X * 0.5);
    near(
        a.root_delta(id, 0., 1_000_000.25)?.translation,
        DVec3::X * 2_000_000.5,
    );
    // Refuse the proposed move (a wall). The body stays at its
    // controller's XZ, but its clip's up-down motion remains visible.
    a.pose(0.5, &mut pieces)?;
    near(pieces[0].joint, start + DVec3::Y * (0.938 + 0.16));
    let at = a.root_delta(id, 0., 0.5)?.apply(a.actors[0].root)?;
    a.actors[0].root = at;
    a.pose(0.5, &mut pieces)?;
    near(
        pieces[0].joint,
        start + DVec3::X + DVec3::Y * (0.938 + 0.16),
    );
    assert!(Animations::bounds(&pieces, id).unwrap().lo[0] > start.x);
    let mut deltas = vec![];
    a.root_deltas(0.5, 1., &mut deltas)?;
    assert_eq!(deltas, vec![(id, a.root_delta(id, 0.5, 1.)?)]);
    a.actors[0].speed = -2.;
    a.actors[0].phase_s = 0.25;
    near(a.root_delta(id, 0., 2.)?.translation, -8. * DVec3::X);
    a.actors[0].looping = Some(false);
    near(a.root_delta(id, -2., 2.)?.translation, -2. * DVec3::X);
    a.actors[0].speed = 0.;
    same(a.root_delta(id, -100., 100.)?, RootDelta::IDENTITY);
    a.actors[0].enabled = false;
    assert!(a.root_delta(id, f64::NAN, 0.).is_err());
    a.root_deltas(0., 1., &mut deltas)?;
    assert!(deltas.is_empty());
    Ok(())
}

#[test]
fn composition_of_turning_strides_and_changing_the_binding_is_atomic() -> Result<()> {
    let mut a = scene("walker", &route())?.animations()?;
    let id = a.actors[0].id;
    a.actors[0].clip = "turn".into();
    let config = RootMotion::new("torso", Axes::Planar);
    a.set_root_motion(id, Some(config.clone()))?;
    assert!(a
        .set_root_motion(id, Some(RootMotion::new("absent", Axes::Rigid)))
        .is_err());
    assert_eq!(a.actors[0].root_motion(), Some(&config));
    let one = a.root_delta(id, 0., 1.)?;
    near(one.translation, 2. * DVec3::X);
    near(one.rotation * DVec3::X, DVec3::Z);
    near(
        a.root_delta(id, 0., 2.)?.translation,
        DVec3::new(2., 0., 2.),
    );
    same(a.root_delta(id, -1., 3.)?, RootDelta::IDENTITY);
    let mut subdivided = RootDelta::IDENTITY;
    for i in -48..113 {
        subdivided = subdivided.then(a.root_delta(id, i as f64 / 60., (i + 1) as f64 / 60.)?);
    }
    let whole = a.root_delta(id, -48. / 60., 113. / 60.)?;
    same(subdivided, whole);
    same(a.root_delta(id, 113. / 60., -48. / 60.)?, whole.inverse());
    let mut pieces = vec![];
    a.pose(0.5, &mut pieces)?;
    near(pieces[0].joint, DVec3::new(32., 8.938, 32.));
    near(pieces[0].rotation * DVec3::X, DVec3::X);
    a.set_root_motion(id, None)?;
    same(a.root_delta(id, 0., 1.)?, RootDelta::IDENTITY);
    a.pose(0.5, &mut pieces)?;
    near(pieces[0].joint, DVec3::new(33., 8.938, 32.));
    let mut root = WorldTransform::default();
    root.scale = 2.;
    root.rot = Quat::from_rotation_y(-std::f32::consts::FRAC_PI_2);
    near(one.apply(root)?.at.into(), DVec3::Z * 4.);
    let malformed = RootDelta {
        rotation: DQuat::from_xyzw(0., 0., 0., 2.),
        ..one
    };
    assert!(malformed.apply(root).is_err());
    Ok(())
}

#[test]
fn crossfades_integrate_travel_and_ignore_clip_origin_offsets() -> Result<()> {
    let mut a = scene("walker", &route())?.animations()?;
    let id = a.actors[0].id;
    a.crossfade(id, Playback::new("run"), 10., 2.)?;
    // 1 s at 2 m/s, 2 s ramp to 4 m/s, 1 s at 4 m/s.
    let full = a.root_delta(id, 9., 13.)?;
    near(full.translation, 12. * DVec3::X);
    let mut pieces = vec![];
    a.pose(11.5, &mut pieces)?;
    near(pieces[0].joint, DVec3::new(32., 8.978, 32.));
    let partial = a
        .root_delta(id, 9., 10.6)?
        .then(a.root_delta(id, 10.6, 11.)?)
        .then(a.root_delta(id, 11., 13.)?);
    same(full, partial);
    a.crossfade(id, Playback::new("stride"), 11., 1.)?;
    let interrupt = a.root_delta(id, 11., 12.)?;
    near(interrupt.translation, DVec3::X);
    same(interrupt, a.root_delta(id, 12., 11.)?.inverse());
    assert!(a.root_delta(id, 11., f64::INFINITY).is_err());
    assert!(a.root_delta(id, 0., f64::MAX).is_err());
    Ok(())
}

fn traveler() -> String {
    COURIER.replace(r#""MeshActor": (mesh: "fox", clip: "stride")"#,
        r#""MeshActor":(mesh:"fox",clip:"travel"), "RootMotion":(joint:"Jacket",channels:Horizontal)"#)
}

#[test]
fn skinned_motion_from_an_ancestor_leaves_the_same_in_place_stride() -> Result<()> {
    let mut traveling = scene("courier", &traveler())?.meshes()?;
    let mut in_place = scene("courier", COURIER)?.meshes()?;
    let id = traveling.actors()[0].id;
    let length = traveling
        .assets()
        .next()
        .unwrap()
        .clips()
        .find(|(k, _)| *k == "travel")
        .unwrap()
        .1;
    assert_eq!(traveling.actors()[0].root_motion().unwrap().joint, "Jacket");
    assert!(traveling
        .asset("fox")
        .unwrap()
        .node_names()
        .any(|name| name == "Pelvis"));
    near(
        traveling.root_delta(id, 0., length * 4.5)?.translation,
        8.1 * DVec3::X,
    );
    near(
        traveling
            .root_delta(id, length * 0.25, -length * 0.25)?
            .translation,
        -0.9 * DVec3::X,
    );
    let root = WorldTransform {
        at: [2e6, -15., -2e6],
        scale: 1.5,
        rot: Quat::from_rotation_y(-0.4),
    };
    traveling.actors_mut().next().unwrap().root = root;
    in_place.actors_mut().next().unwrap().root = root;
    let eye = DVec3::from(root.at) + DVec3::new(3., 2., 4.);
    let (mut a, mut b) = (Poses::default(), Poses::default());
    for t in [-0.01, 0., 0.26, 0.5, 0.8, 1., 1.75] {
        traveling.pose(t * length, eye, &mut a)?;
        in_place.pose(t * length, eye, &mut b)?;
        near(
            a.bounds(id).unwrap().lo.into(),
            b.bounds(id).unwrap().lo.into(),
        );
        near(
            a.bounds(id).unwrap().hi.into(),
            b.bounds(id).unwrap().hi.into(),
        );
        assert_eq!(a.frame().joints.len(), 15);
        for (p, q) in a.frame().joints.iter().zip(&b.frame().joints) {
            for (m, n) in p.rows.iter().flatten().zip(q.rows.iter().flatten()) {
                assert!((m - n).abs() < 2e-6, "{m} vs {n} at {t}");
            }
        }
    }
    let mut all = vec![];
    traveling.root_deltas(0., length, &mut all)?;
    assert_eq!(all.len(), 1);
    let result = all[0].1.apply(root)?;
    near(
        result.at.into(),
        DVec3::from(root.at) + root.rot.as_dquat() * DVec3::X * 2.7,
    );
    let old = traveling.actors()[0].root_motion().cloned();
    assert!(traveling
        .set_root_motion(id, Some(RootMotion::new("missing", Axes::Planar)))
        .is_err());
    assert_eq!(traveling.actors()[0].root_motion(), old.as_ref());
    traveling.set_root_motion(id, Some(RootMotion::new("Pelvis", Axes::Translation)))?;
    near(
        traveling.root_delta(id, 0., 0.25 * length)?.translation,
        DVec3::new(0.45, -0.048, 0.),
    );
    // At 3 s the courier is at the crest of its stride. Two seconds
    // later the cubic track finishes lower. Fading to rest retains half
    // of that displacement, including the vertical component.
    let outgoing = traveling.root_delta(id, 3., 5.)?.translation;
    assert!((outgoing.x - 3.).abs() < 1e-5 && (-0.037..-0.035).contains(&outgoing.y));
    traveling.crossfade(id, Playback::new(""), 3., 2.)?;
    near(
        traveling.root_delta(id, 3., 5.)?.translation,
        0.5 * outgoing,
    );
    same(traveling.root_delta(id, 5., 6.)?, RootDelta::IDENTITY);
    Ok(())
}

#[test]
fn turn_and_bob_can_stay_in_the_visible_pose_or_follow_the_controller() -> Result<()> {
    let mut a = scene("walker", &route())?.animations()?;
    let id = a.actors[0].id;
    a.set_root_motion(id, Some(RootMotion::new("belt", Axes::Rigid)))?;
    let motion = a.root_delta(id, 0., 0.5)?;
    near(motion.translation, DVec3::new(1., 0.16, 0.));
    let mut p = vec![];
    a.pose(0.5, &mut p)?;
    near(p[0].joint, DVec3::new(32., 8.938, 32.));
    a.actors[0].clip = "turn".into();
    let motion = a.root_delta(id, 0., 0.5)?;
    assert!(
        motion
            .rotation
            .dot(DQuat::from_rotation_y(-std::f64::consts::FRAC_PI_4))
            .abs()
            > 0.999999
    );
    a.set_root_motion(id, Some(RootMotion::new("torso", Axes::Horizontal)))?;
    same(
        a.root_delta(id, 0., 0.5)?,
        RootDelta {
            translation: DVec3::X,
            ..RootDelta::IDENTITY
        },
    );
    a.pose(0.5, &mut p)?;
    assert!(p[0].rotation.dot(motion.rotation).abs() > 0.999999);
    Ok(())
}

#[test]
fn authored_root_changes_follow_undo_and_live_actor_lists() -> Result<()> {
    use voxel_scene::{Change, Fields, IdText, Target};
    let mut scene = scene("walker", &route())?;
    let mut actors = scene.animations()?;
    let id = actors.actors[0].id;
    let undo = scene.apply(Change::SetPart {
        target: Target::Entity(IdText("worker".into())),
        kind: "RootMotion".into(),
        fields: Some(Fields::of(&RootMotion::new("torso", Axes::Translation))?),
    })?;
    actors.sync_instances(&scene)?;
    near(
        actors.root_delta(id, 0., 0.5)?.translation,
        DVec3::new(1., 0.16, 0.),
    );
    scene.apply(undo)?;
    actors.sync_instances(&scene)?;
    near(actors.root_delta(id, 0., 0.5)?.translation, DVec3::X);
    Ok(())
}
