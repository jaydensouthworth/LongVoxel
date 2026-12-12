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

#[test]
fn route_worker_reuses_unchanged_rigs_and_drops_them_on_a_rig_edit() -> Result<()> {
    use voxel_scene::{animation::Rig, Cost};
    let mut s = read("muster")?;
    let id = s.id("lake.1").unwrap();
    let initial = s.crowd()?;
    let mut f = s.typed::<Formation>(id).unwrap().clone();
    f.patrol = vec![[12., 0., 9.], [12., 0., -6.]];
    s.apply(edit("lake.1", &f)?)?;
    let costs = s.drain();
    assert!(costs.contains(&Cost::Formation));
    assert!(!costs.contains(&Cost::Rig));
    let plan = s.plan_crowd(Some(&initial))?;
    let moved = std::thread::spawn(move || plan.run()).join().unwrap()?;
    assert_eq!(moved.len(), initial.len());
    assert!(moved.shares_models(&initial));
    let mut rig = s.rig("worker")?;
    rig.parts[0].at[1] += 0.125;
    s.apply(Change::SetPart {
        target: Target::Def(Rig::NAME.into(), "worker".into()),
        kind: Rig::NAME.into(),
        fields: Some(Fields::of(&rig)?),
    })?;
    assert!(s.drain().contains(&Cost::Rig));
    let fresh = s.plan_crowd(Some(&moved))?.run()?;
    assert!(!fresh.shares_models(&moved));
    f.grounded = true;
    f.patrol = vec![[10_000., 0., 10_000.]];
    reject(&mut s, edit("lake.1", &f)?, "walk map");
    assert!(!s.typed::<Formation>(id).unwrap().grounded);
    Ok(())
}

#[test]
#[ignore = "CPU timing of worker dispatch and full versus reused rig rebuilds"]
fn measure_formation_edits() -> Result<()> {
    use std::time::Instant;
    let mut s = read("muster64")?;
    let initial = s.crowd()?;
    assert_eq!(initial.len(), 65536);
    let id = s.id("lake.1").unwrap();
    let mut f = s.typed::<Formation>(id).unwrap().clone();
    let mut samples = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    for i in 0..40 {
        f.patrol = vec![[12., 0., i as f64 * 0.5 + 0.5]];
        let change = edit("lake.1", &f)?;
        let a = Instant::now();
        s.apply(change)?;
        let b = Instant::now();
        let plan = s.plan_crowd(Some(&initial))?;
        let c = Instant::now();
        let fast = plan.run()?;
        let d = Instant::now();
        let full = s.crowd()?;
        let e = Instant::now();
        assert_eq!(fast.len(), full.len());
        assert!(fast.shares_models(&initial));
        for (slot, t) in samples.iter_mut().zip([b - a, c - b, d - c, e - d]) {
            slot.push(t);
        }
    }
    for (name, mut ts) in ["apply", "capture", "reuse", "rebake"]
        .into_iter()
        .zip(samples)
    {
        ts.sort_unstable();
        eprintln!("{name} p50={:?} p95={:?} max={:?}", ts[20], ts[38], ts[39]);
    }
    Ok(())
}

#[test]
fn camera_cut_and_align_are_atomic_through_scaled_parents_and_weak_layers() -> Result<()> {
    use voxel_scene::{
        kinds::{Spawn, View},
        Layer, Stack, Start,
    };
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/scenes/walker/camera-cuts.scene.ron");
    let content = r#"(format:1,name:"cuts",role:Scene,layers:[File("walker.scene.ron")],
        entities:[
         (id:"rig",parts:{"Transform":(at:(-2000000.,400.,1000000.),scale:1.75,rot:YawPitch(-57.,13.))}),
         (id:"alt",parent:Some("rig"),parts:{"Transform":(scale:0.5),"View":(exposure:1.75)}),
         (id:"muted",off:true,parts:{"View":()}),
        ])"#;
    let reg = Registry::core();
    let over = Overrides::default();
    let mut s = Scene::of(
        Stack::open_layer(Layer::parse(&path, content)?, &reg, &over)?,
        &reg,
        &over,
    )?;
    let from = s.id("view").unwrap();
    let to = s.id("alt").unwrap();
    let old = *s.start();
    assert_eq!(s.start_view_id()?, from);
    assert!(s.start_view_change(s.id("muted").unwrap()).is_err());
    assert!(s.start_view_change(s.id("rig").unwrap()).is_err());
    let shot = Start {
        at: [28.0625, 10.3125, -70000.125],
        yaw_deg: 78.,
        pitch_deg: -31.,
        fov_deg: 76.,
    };
    assert!(s
        .align_view_change(
            to,
            Start {
                fov_deg: 0.,
                ..shot
            }
        )
        .is_err());
    let edit = Change::Group(vec![
        s.align_view_change(to, shot)?,
        s.start_view_change(to)?,
    ]);
    let undo = s.apply(edit)?;
    assert_eq!(s.start_view_id()?, to);
    assert_eq!(s.typed::<Transform>(to).unwrap().scale, 0.5);
    assert_eq!(s.typed::<View>(to).unwrap().exposure, 1.75);
    assert_eq!(s.env().exposure, 1.75);
    assert!(s.typed::<Spawn>(from).is_none());
    let start = *s.start();
    for (expect, actual) in shot.at.into_iter().zip(start.at) {
        assert!((expect - actual).abs() < 1e-8);
    }
    assert!(
        (start.yaw_deg - shot.yaw_deg).abs() < 1e-4
            && (start.pitch_deg - shot.pitch_deg).abs() < 1e-4
    );
    assert_eq!(start.fov_deg, shot.fov_deg);
    let redo = s.apply(undo)?;
    assert_eq!(*s.start(), old);
    assert_eq!(s.start_view_id()?, from);
    assert!(!s.has_unsaved_changes());
    s.apply(redo)?;
    assert_eq!(*s.start(), start);
    Ok(())
}
