//! Inspector edits are atomic even when the old and new scene both parse.
use anyhow::Result;
use std::path::Path;
use voxel_scene::{
    animation::{Animated, MotionChannels, RootMotion},
    crowd::Formation,
    kinds::{Rot, Transform},
    mesh::MeshActor,
    Change, Fields, IdText, Overrides, Part, Registry, Scene, Target,
};

fn read(name: &str) -> Result<Scene> {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../assets/scenes/{name}/{name}.scene.ron"));
    let mut scene = Scene::read(&file, &Registry::core(), &Overrides::default())?;
    scene.drain();
    Ok(scene)
}

fn edit<T: Part>(id: &str, value: &T) -> Result<Change> {
    Ok(Change::SetPart {
        target: Target::Entity(IdText(id.into())),
        kind: T::NAME.into(),
        fields: Some(Fields::of(value)?),
    })
}

fn reject(s: &mut Scene, change: Change, needle: &str) {
    let revision = s.inspection_revision();
    let dirty = s.stack().dirty();
    let err = s.apply(change).err().expect("invalid edit was committed");
    assert!(format!("{err:#}").contains(needle), "{err:#}");
    assert_eq!(s.inspection_revision(), revision);
    assert_eq!(s.stack().dirty(), dirty);
    assert!(s.drain().is_empty());
}

#[test]
fn invalid_voxel_bindings_roll_back_even_in_a_group() -> Result<()> {
    let mut s = read("walker")?;
    let id = s.id("worker").unwrap();
    let mut bad = s.typed::<Animated>(id).unwrap().clone();
    let mut pose = s.typed::<Transform>(id).unwrap().clone();
    let original = pose.at;
    pose.at[2] += 12.;
    bad.clip = "typo".into();
    reject(
        &mut s,
        Change::Group(vec![edit("worker", &pose)?, edit("worker", &bad)?]),
        "typo",
    );
    assert_eq!(s.typed::<Transform>(id).unwrap().at, original);
    assert_eq!(s.typed::<Animated>(id).unwrap().clip, "march");
    assert!(s.set(id, &bad).is_err());
    reject(
        &mut s,
        edit(
            "worker",
            &RootMotion::new("missing", MotionChannels::Planar),
        )?,
        "missing",
    );
    assert!(s.typed::<RootMotion>(id).is_none());
    s.animations()?;
    Ok(())
}

#[test]
fn invalid_mesh_clips_and_root_motion_preserve_the_undo_boundary() -> Result<()> {
    let mut s = read("courier")?;
    let id = s.id("courier").unwrap();
    let mut live = s.meshes()?;
    let mut a = s.typed::<MeshActor>(id).unwrap().clone();
    a.clip = "travel".into();
    let undo = s.apply(edit("courier", &a)?)?;
    s.drain();
    a.clip = "bad-clip".into();
    assert!(s.set(id, &a).is_err());
    reject(&mut s, edit("courier", &a)?, "bad-clip");
    reject(
        &mut s,
        edit(
            "courier",
            &RootMotion::new("absent", MotionChannels::Planar),
        )?,
        "absent",
    );
    assert!(live.try_sync_instances(&s)?);
    assert_eq!(live.actors()[0].clip, "travel");
    s.apply(undo)?;
    assert!(live.try_sync_instances(&s)?);
    assert_eq!(live.actors()[0].clip, "stride");
    assert!(s.stack().dirty().is_empty());
    Ok(())
}

#[test]
fn formation_limits_and_incremental_poses_use_the_same_checks_as_spawn() -> Result<()> {
    let mut s = read("muster")?;
    let id = s.id("lake.1").unwrap();
    let mut f = s.typed::<Formation>(id).unwrap().clone();
    let mut t = s.typed::<Transform>(id).unwrap().clone();
    let initial = t.clone();
    f.size = [1024, 1024];
    reject(&mut s, edit("lake.1", &f)?, "1048576");
    f.size = [4, 4];
    f.clip = "absent".into();
    reject(&mut s, edit("lake.1", &f)?, "absent");
    f.clip = "march".into();
    f.stride_m = 0.;
    reject(&mut s, edit("lake.1", &f)?, "stride");
    assert!(s.set(id, &f).is_err());
    t.scale = 3.;
    reject(&mut s, edit("lake.1", &t)?, "unit scale");
    t.scale = 1.;
    t.rot = Rot::YawPitch(20., 25.);
    assert!(s.set(id, &t).is_err());
    assert_eq!(s.typed::<Transform>(id).as_deref(), Some(&initial));
    assert_eq!(s.stage().placed(s.row_of(id).unwrap()).scale, 1.);
    assert_eq!(s.typed::<Formation>(id).unwrap().size, [32, 64]);
    assert!(s.stack().dirty().is_empty());
    assert!(s.drain().is_empty());
    t.rot = Rot::Yaw(35.);
    let undo = s.apply(edit("lake.1", &t)?)?;
    assert_eq!(s.typed::<Transform>(id).as_deref(), Some(&t));
    s.apply(undo)?;
    assert_eq!(s.typed::<Transform>(id).as_deref(), Some(&initial));
    assert!(s.stack().dirty().is_empty());
    Ok(())
}

#[test]
fn grounded_rig_preview_uses_the_real_animation_and_a_bounded_volume() -> Result<()> {
    let s = read("walker")?;
    let actor = s.new_actor("worker")?;
    let budget = 8 << 20;
    let a = s.bake_rig_pose(&actor, 0., budget)?;
    let b = s.bake_rig_pose(&actor, 0.3, budget)?;
    let grid = a.grid();
    assert_eq!(grid.pivot[1], 0.);
    assert!(grid.size[1] >= 26 && grid.size[1] <= 32, "{grid:?}");
    assert_ne!(a.voxels(), b.voxels());
    assert!(a.voxels().contains(&s.material("visor").unwrap()));
    assert!(s.bake_rig_pose(&actor, 0., a.voxels().len() - 1).is_err());
    assert!(s.stack().dirty().is_empty());
    Ok(())
}
