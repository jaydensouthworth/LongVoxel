use anyhow::Result;
use glam::DVec3;
use std::path::Path;
use voxel_scene::{
    animation::{ActorKind, Events, Marker},
    kinds::Rot,
    mesh::{Meshes, Poses},
    Cost, Overrides, Registry, Scene,
};

fn load(name: &str) -> Result<Scene> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../assets/scenes/{name}/{name}.scene.ron"));
    Scene::read(&path, &Registry::core(), &Overrides::default())
}

#[test]
fn marker_edits_keep_assets_resident_and_undo_restores_event_dispatch() -> Result<()> {
    for (scene_name, kind) in [("courier", ActorKind::Mesh), ("walker", ActorKind::Voxel)] {
        let mut scene = load(scene_name)?;
        let mut actors = scene.animations()?;
        let mut meshes = scene.meshes()?;
        let id = if kind == ActorKind::Voxel {
            actors.actors[0].id
        } else {
            meshes.actors()[0].id
        };
        let tl = scene.timeline(id, kind, None, &meshes)?;
        assert!(tl.tracks.iter().any(|t| !t.times.is_empty()));
        assert!(tl
            .set_markers(
                &scene,
                vec![Marker {
                    t: tl.seconds + 1.,
                    name: "bad".into()
                }]
            )
            .is_err());
        assert!(!scene.has_unsaved_changes());
        let change = tl.set_markers(
            &scene,
            vec![Marker {
                t: 0.1,
                name: "test".into(),
            }],
        )?;
        scene.drain();
        let undo = scene.apply(change)?;
        assert_eq!(scene.drain(), [Cost::Markers]);
        assert!(!tl.current(&scene));
        assert!(tl.set_markers(&scene, vec![]).is_err());
        let mut events = Events::new(5);
        let mut update = |scene: &Scene| -> Result<Vec<String>> {
            actors.sync_markers(scene)?;
            meshes.sync_markers(scene)?;
            Ok(events
                .between(0., 0.2, Some(&actors), Some(&meshes))?
                .iter()
                .map(|ev| ev.name.to_string())
                .collect())
        };
        assert_eq!(update(&scene)?, ["test"]);
        scene.apply(undo)?;
        assert_eq!(scene.drain(), [Cost::Markers]);
        assert!(!scene.has_unsaved_changes());
        assert!(!update(&scene)?.iter().any(|name| name == "test"));
    }
    Ok(())
}

#[test]
fn scrub_is_independent_of_phase_rate_and_looping_and_restores_without_advancing() -> Result<()> {
    let scene = load("courier")?;
    let mut meshes = scene.meshes()?;
    let id = meshes.actors()[0].id;
    let tl = scene.timeline(id, ActorKind::Mesh, Some("travel"), &meshes)?;
    assert_ne!(tl.assigned, tl.name);
    assert!(tl.set_key(&scene, 0, Some(0), None).is_err());
    let actor = meshes.actors_mut().next().unwrap();
    actor.speed = 0.;
    actor.phase_s = 0.19;
    let mut poses = Poses::default();
    let eye = DVec3::splat(32.);
    meshes.pose(0., eye, &mut poses)?;
    let before = poses.frame().joints.clone();
    meshes.pose_with_preview(19., eye, &mut poses, Some(tl.preview(tl.seconds)))?;
    let last = poses.frame().joints.clone();
    meshes.pose_with_preview(0., eye, &mut poses, Some(tl.preview(0.)))?;
    assert_ne!(poses.frame().joints, last);
    meshes.pose(20., eye, &mut poses)?;
    assert_eq!(poses.frame().joints, before);
    Ok(())
}

#[test]
fn edit_a_copy_of_the_shared_voxel_clip_retime_and_undo_every_change() -> Result<()> {
    let mut scene = load("walker")?;
    let meshes = Meshes::default();
    let actors = scene.animations()?;
    let id = actors.actors[0].id;
    let timeline = |s: &Scene| s.timeline(id, ActorKind::Voxel, None, &meshes);
    let source = timeline(&scene)?;
    assert!(source.duplicate(&scene, &source.name).is_err());
    let undo_copy = scene.apply(source.duplicate(&scene, "step")?)?;
    let copy = timeline(&scene)?;
    assert_eq!(copy.name, "step");
    let track = copy
        .tracks
        .iter()
        .position(|c| !c.times.is_empty())
        .unwrap();
    let t = copy.seconds * 0.123;
    let mut key = copy.key_at(track, t)?;
    let mut pieces = Vec::new();
    actors.pose_with_preview(9., &mut pieces, Some(source.preview(t)))?;
    let positions = pieces.iter().map(|p| p.joint).collect::<Vec<_>>();
    key.offset[0] += 0.7;
    let saved = key;
    key.rot = Rot::Quat(0., 0., 0., 0.);
    assert!(copy.set_key(&scene, track, None, Some(key)).is_err());
    let undo_key = scene.apply(copy.set_key(&scene, track, None, Some(saved))?)?;
    let edited = timeline(&scene)?;
    assert_eq!(edited.key_at(track, t)?, saved);
    assert!(edited.set_key(&scene, track, None, Some(saved)).is_err());
    let result = scene.animations()?;
    result.pose_with_preview(0., &mut pieces, Some(edited.preview(t)))?;
    assert!(pieces
        .iter()
        .zip(&positions)
        .any(|(p, q)| p.joint.distance(*q) > 0.6));
    result.pose_with_preview(0., &mut pieces, Some(source.preview(t)))?;
    assert!(pieces
        .iter()
        .zip(&positions)
        .all(|(p, q)| p.joint.distance(*q) < 1e-6));
    let undo_time = scene.apply(edited.retime(&scene, edited.seconds * 2., false)?)?;
    let stretched = timeline(&scene)?;
    assert_eq!(stretched.key_at(track, 2. * t)?.offset, saved.offset);
    assert!(!stretched.looping);
    assert!(stretched
        .markers
        .iter()
        .zip(&edited.markers)
        .all(|(a, b)| (a.t - b.t * 2.).abs() < 1e-9));
    scene.apply(undo_time)?;
    scene.apply(undo_key)?;
    scene.apply(undo_copy)?;
    assert_eq!(timeline(&scene)?.assigned, source.name);
    assert!(!scene.has_unsaved_changes());
    Ok(())
}
