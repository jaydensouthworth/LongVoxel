//! Structural placement edits must update the already connected voxel source.
use super::*;
use crate::kinds::{Placed, Rot};
use crate::ReparentMode::{KeepLocal, KeepWorld};
use std::sync::Arc;

fn fixture(dir: &Scratch) -> PathBuf {
    dir.file("base.ron", r#"(format:1,name:"base",role:Layer,
        defs:{"world":{"frame":(depth:5,block:16,voxel_m:0.0625)},
              "material":{"rock":(id:1,look:Hard(albedo:(0.3,0.3,0.3)))},
              "model":{"cube":(from:Made(by:"core:box",with:(size:(16,16,16),material:"rock")))},
              "layer":{"floor":(is:Generator(kind:"core:flat",with:(surface:"rock"))),
                      "props":(is:Placed(by:List)),"other":(is:Placed(by:List)),"hidden":(is:Placed(by:List))}},
        entities:[(id:"start",parts:{"Spawn":(),"View":()}),
          (id:"early",parent:Some("mount"),parts:{"Transform":(at:(4.,0.,0.)),"Light":(intensity:6.),"Placed":(layer:"props",model:"cube")}),
          (id:"shelved",off:true,parts:{"Light":(),"Placed":(layer:"props",model:"missing")}),
          (id:"mount",parent:Some("pivot"),parts:{"Transform":(rot:Yaw(37),scale:1.25)}),
          (id:"pivot",parts:{"Transform":(at:(2000000.125,54.,-2000000.25))}),
          (id:"inactive",off:true)])"#);
    dir.file(
        "top.ron",
        r#"(format:1,name:"top",role:Scene,layers:[File("base.ron")],
        over:(hide:{"layer":["hidden"]}),entities:[(id:"last",parts:{"Light":()})])"#,
    )
}

fn cube(name: &str, layer: &str, parent: &str) -> Result<Record> {
    let mut record = Record::new(name, "Cube")
        .with(&Transform {
            at: [0., 2.125, -2.],
            rot: Rot::Yaw(17.),
            scale: 0.75,
        })?
        .with(&Placed {
            layer: layer.into(),
            model: "cube".into(),
        })?;
    record.parent = Some(IdText(parent.into()));
    Ok(record)
}

fn centre(s: &Scene, id: Id) -> Result<[i64; 3]> {
    let b = s.placed_bounds(id)?.unwrap();
    Ok([0, 1, 2].map(|a| ((b.lo[a] + b.hi[a]) * 8.).floor() as i64))
}

fn compare_stage(s: &Scene) -> Result<()> {
    let expected = s.stack.compose(&s.reg)?;
    assert_eq!(s.stage, expected);
    assert_eq!(s.hand_targets, crate::hand::validate(&expected, &s.reg)?);
    let world = crate::world::build(&expected, &s.reg)?;
    let made = crate::effects::build(&expected, &world, &s.stack.built)?;
    assert_eq!(s.local_lights().1, made.lamps.values);
    assert_eq!(s.world().ids().len(), expected.entities().len());
    for (row, record) in expected.entities().iter().enumerate() {
        let id = expected.id(row);
        let e = s.world().by_id(id).unwrap();
        assert_eq!(
            *s.world().get::<WorldTransform>(e).unwrap(),
            expected.placed(row)
        );
        assert_eq!(s.world().get::<Off>(e).is_none(), expected.in_use(row));
        assert_eq!(
            s.typed::<Transform>(id).as_deref(),
            expected.part::<Transform>(record)?.as_ref()
        );
        assert_eq!(
            s.typed::<View>(id).as_deref(),
            expected.part::<View>(record)?.as_ref()
        );
        assert_eq!(
            s.typed::<Light>(id).as_deref(),
            expected.part::<Light>(record)?.as_ref()
        );
        assert_eq!(
            s.typed::<Placed>(id).as_deref(),
            expected.part::<Placed>(record)?.as_ref()
        );
        assert_eq!(
            s.world().get::<Parent>(e).map(|p| p.0),
            expected.parents[row].map(|p| s.world().by_id(expected.id(p)).unwrap())
        );
    }
    Ok(())
}

fn edit(scene: &mut Scene, change: Change, boxes: usize) -> Result<Change> {
    let (undo, count) = checked_edit(scene, change)?;
    assert_eq!(count, boxes);
    Ok(undo)
}

fn checked_edit(scene: &mut Scene, change: Change) -> Result<(Change, usize)> {
    let before = scene.stage.clone();
    let source = scene.voxels()?;
    let other = scene.id("last").unwrap();
    let handle = scene.world().by_id(other);
    scene.drain();
    scene.take_placement_boxes();
    let undo = scene.apply(change)?;
    let costs = crate::scene::costs_between(&before, &scene.stage, &scene.reg);
    assert_eq!(
        scene.drain(),
        costs
            .into_iter()
            .filter(|c| *c != Cost::Nothing)
            .collect::<Vec<_>>()
    );
    let count = scene.take_placement_boxes().len();
    assert!(Arc::ptr_eq(&source, &scene.voxels()?));
    assert_eq!(scene.world().by_id(other), handle);
    compare_stage(scene)?;
    Ok((undo, count))
}

#[test]
fn reparent_preserves_the_selected_space_handles_and_authored_order() -> Result<()> {
    let dir = Scratch::new("placement-reparent");
    let path = fixture(&dir);
    let open = || Scene::read(&path, &Registry::core(), &Overrides::default());
    let mut s = open()?;
    let frame = Record::new("vehicle", "Vehicle").with(&Transform {
        at: [-2_000_000.125, 145., 2_000_000.25],
        rot: Rot::YawPitch(21., -33.),
        scale: 2.,
    })?;
    let vehicle = frame.id.id()?;
    let prop = cube("prop", "other", "mount")?.with(&Light::default())?;
    let prop_id = prop.id.id()?;
    let mut camera = Record::new("camera", "Camera").with(&View::default())?;
    camera.parent = Some(prop.id.clone());
    let lens = camera.id.id()?;
    let mut off = cube("off", "other", "prop")?.with(&Light::default())?;
    off.off = true;
    edit(
        &mut s,
        Change::Group(
            vec![frame, camera, off, prop]
                .into_iter()
                .map(Change::Add)
                .collect(),
        ),
        1,
    )?;
    let mount = s.id("mount").unwrap();
    let early = s.id("early").unwrap();
    let original = s.stage.clone();
    let handles = [mount, early, prop_id, lens].map(|id| s.world().by_id(id).unwrap());
    struct LiveOnly;
    s.entities.insert(handles[2], LiveOnly);
    let start = centre(&s, prop_id)?;
    let keep = s.reparent_branch(mount, Some(vehicle), KeepWorld)?;
    let (undo, _) = checked_edit(&mut s, keep)?;
    for (id, handle) in [mount, early, prop_id, lens].into_iter().zip(handles) {
        assert_eq!(s.world().by_id(id), Some(handle));
        let row = s.row_of(id).unwrap();
        let (old, new) = (original.placed(row), s.stage.placed(row));
        assert!((glam::DVec3::from(old.at) - glam::DVec3::from(new.at)).length() < 0.00001);
        assert!(new.rot.dot(old.rot).abs() > 0.999999);
        assert_eq!(new.scale, old.scale);
    }
    assert_eq!(s.pick_placed_at(start)?.unwrap().id, prop_id);
    assert!(s.hand_targets.contains(&vehicle));
    assert!(!s.hand_targets.contains(&s.id("pivot").unwrap()));
    assert_eq!(s.save()?, vec![path.clone()]);
    let saved = open()?;
    assert_eq!(saved.stage, s.stage);
    assert_eq!(saved.pick_placed_at(start)?.unwrap().id, prop_id);
    let (redo, _) = checked_edit(&mut s, undo)?;
    assert_eq!(s.stage, original);
    let (undo, _) = checked_edit(&mut s, redo)?;
    assert_eq!(s.stage, saved.stage);
    checked_edit(&mut s, undo)?;
    let disabled = s.reparent_branch(prop_id, s.id("inactive"), KeepLocal)?;
    let restore = edit(&mut s, disabled, 1)?;
    assert!(s.placed_bounds(prop_id)?.is_none());
    assert!(s.world().get::<Off>(handles[3]).is_some());
    edit(&mut s, restore, 1)?;
    let detached = s.reparent_branch(prop_id, None, KeepLocal)?;
    let restore = edit(&mut s, detached, 2)?;
    assert_eq!(
        s.stage.placed(s.row_of(prop_id).unwrap()).at,
        [0., 2.125, -2.]
    );
    assert!(s.world().get::<Parent>(handles[2]).is_none());
    edit(&mut s, restore, 2)?;
    assert_eq!(s.stage, original);
    assert!(s.world().get::<LiveOnly>(handles[2]).is_some());
    Ok(())
}

#[test]
fn reparent_persists_only_adjusted_fields_and_removes_synthesized_poses_on_undo() -> Result<()> {
    let dir = Scratch::new("placement-reparent-sparse");
    let path = fixture(&dir);
    let mut s = Scene::read(&path, &Registry::core(), &Overrides::default())?;
    let mut marker = Record::new("marker", "Marker");
    marker.parent = Some(IdText("mount".into()));
    let id = marker.id.id()?;
    edit(&mut s, Change::Add(marker), 0)?;
    let original = s.stage.clone();
    let change = s.reparent_branch(id, None, KeepWorld)?;
    let undo = edit(&mut s, change, 0)?;
    assert!(s.typed::<Transform>(id).is_some());
    assert_eq!(
        s.stage.placed(s.row_of(id).unwrap()).at,
        original.placed(s.row_of(id).unwrap()).at
    );
    edit(&mut s, undo, 0)?;
    assert!(s.typed::<Transform>(id).is_none());
    assert_eq!(s.stage, original);
    let change = s.reparent_branch(s.id("mount").unwrap(), None, KeepWorld)?;
    let undo = edit(&mut s, change, 0)?;
    let over = s
        .stack
        .layers()
        .last()
        .unwrap()
        .over
        .entities
        .get("mount")
        .unwrap();
    let fields = over.parts.get(Transform::NAME).unwrap();
    assert_eq!(fields.0.len(), 1);
    assert!(fields.get("at").is_some());
    assert_eq!(over.parent, Some(None));
    s.save()?;
    assert_eq!(
        Scene::read(&path, &Registry::core(), &Overrides::default())?.stage,
        s.stage
    );
    edit(&mut s, undo, 0)?;
    assert_eq!(s.stage, original);
    Ok(())
}

#[test]
fn light_edits_follow_stable_entities_without_rebuilding_effects() -> Result<()> {
    let dir = Scratch::new("incremental-light");
    let path = fixture(&dir);
    let mut s = Scene::read(&path, &Registry::core(), &Overrides::default())?;
    let mount = s.id("mount").unwrap();
    let child = s.id("early").unwrap();
    let other = *s.local_lights().1.last().unwrap();
    let version = s.local_lights().0;
    let before = s.stage.clone();
    let lamp = Change::Set {
        target: Target::Entity(IdText("early".into())),
        kind: "Light".into(),
        field: "intensity".into(),
        value: Some(raw("25.")?),
    };
    #[cfg(debug_assertions)]
    let builds = crate::effects::build_count();
    let undo = s.apply(lamp)?;
    assert_eq!(s.local_lights().1[0].intensity, 25.);
    assert_eq!(s.typed::<Light>(child).unwrap().intensity, 25.);
    s.apply(undo)?;
    assert_eq!(s.stage, before);
    let pose = Transform {
        at: [150., 1.25, 7.],
        ..Default::default()
    };
    s.set(mount, &pose)?;
    assert_eq!(
        s.local_lights().1[0].position,
        s.stage.placed(s.row_of(child).unwrap()).at
    );
    assert_eq!(s.local_lights().1[1], other);
    assert_eq!(s.local_lights().0, version + 3);
    s.set(mount, &pose)?;
    s.set(s.id("shelved").unwrap(), &Light::default())?;
    assert_eq!(s.local_lights().0, version + 3);
    #[cfg(debug_assertions)]
    assert_eq!(crate::effects::build_count(), builds);
    compare_stage(&s)
}

#[test]
fn invalid_composed_lamp_position_rolls_back_live_and_authored_parent_motion() -> Result<()> {
    let dir = Scratch::new("invalid-lamp-motion");
    let path = fixture(&dir);
    let mut s = Scene::read(&path, &Registry::core(), &Overrides::default())?;
    let frame = Record::new("frame", "").with(&Transform::default())?;
    let id = frame.id.id()?;
    let pose = Transform {
        at: [f64::MAX, 0., 0.],
        ..Default::default()
    };
    let mut leaf = Record::new("leaf", "")
        .with(&pose)?
        .with(&Light::default())?;
    leaf.parent = Some(frame.id.clone());
    edit(
        &mut s,
        Change::Group(vec![Change::Add(leaf), Change::Add(frame)]),
        0,
    )?;
    s.save()?;
    let original = s.stage.clone();
    let lamps = s.local_lights().1.to_vec();
    let version = (
        s.inspection_revision,
        s.effects_version(),
        s.local_lights().0,
    );
    assert!(s
        .set(id, &pose)
        .unwrap_err()
        .to_string()
        .contains("light position"));
    let change = Change::SetPart {
        target: Target::Entity(IdText("frame".into())),
        kind: "Transform".into(),
        fields: Some(Fields::of(&pose)?),
    };
    assert!(s
        .apply(change)
        .unwrap_err()
        .to_string()
        .contains("light position"));
    assert_eq!(s.stage, original);
    assert_eq!(s.local_lights().1, lamps);
    assert_eq!(
        version,
        (
            s.inspection_revision,
            s.effects_version(),
            s.local_lights().0
        )
    );
    assert!(s.stack.live.over.entities.is_empty());
    assert!(s.drain().is_empty());
    assert!(s.save()?.is_empty());
    compare_stage(&s)
}

#[test]
fn world_reparent_respects_authoring_precedence_and_live_pose_history() -> Result<()> {
    let dir = Scratch::new("placement-reparent-precedence");
    let path = fixture(&dir);
    let mut s = Scene::read(
        &path,
        &Registry::core(),
        &Overrides {
            set: vec![(
                "mount".into(),
                "Transform".into(),
                "at".into(),
                "(3.,0.,1.)".into(),
            )],
            ..Default::default()
        },
    )?;
    let mount = s.id("mount").unwrap();
    assert!(s.reparent_branch(mount, None, KeepWorld).is_err());
    assert!(s.reparent_branch(mount, None, KeepLocal).is_ok());
    assert!(s.save()?.is_empty());

    let mut s = Scene::read(&path, &Registry::core(), &Overrides::default())?;
    let mount = s.id("mount").unwrap();
    let pose = Transform {
        at: [5., 9., 7.],
        rot: Rot::Yaw(15.),
        scale: 2.,
    };
    s.set(mount, &pose)?;
    let before = s.stage.clone();
    let change = s.reparent_branch(mount, None, KeepWorld)?;
    let undo = s.apply(change)?;
    assert_eq!(
        s.stage.placed(s.row_of(mount).unwrap()),
        before.placed(s.row_of(mount).unwrap())
    );
    s.set_target(0)?;
    assert!(s.reparent_branch(mount, s.id("pivot"), KeepWorld).is_err());
    s.apply(undo)?;
    assert_eq!(s.stage, before);
    assert_eq!(*s.typed::<Transform>(mount).unwrap(), pose);
    assert!(s.stack.live.over.entities.get("mount").is_some());
    Ok(())
}

#[test]
fn invalid_parent_or_newly_active_content_leaves_the_entire_scene_alone() -> Result<()> {
    let dir = Scratch::new("placement-reparent-errors");
    let path = fixture(&dir);
    let mut s = Scene::read(&path, &Registry::core(), &Overrides::default())?;
    let zero = Record::new("zero", "No scale").with(&Transform {
        scale: 0.,
        ..Default::default()
    })?;
    let hidden = cube("unavailable", "missing", "inactive")?;
    let mut bad = Record::new("unlit", "Light").with(&Light {
        radius_m: -1.,
        ..Default::default()
    })?;
    bad.parent = Some(IdText("inactive".into()));
    edit(
        &mut s,
        Change::Group(
            vec![bad, hidden, zero]
                .into_iter()
                .map(Change::Add)
                .collect(),
        ),
        0,
    )?;
    s.save()?;
    let original = s.stage.clone();
    let lights = s.local_lights().0;
    let rev = s.inspection_revision;
    let mount = s.id("mount").unwrap();
    assert!(s.reparent_branch(mount, Some(mount), KeepLocal).is_err());
    assert!(s.reparent_branch(mount, s.id("early"), KeepWorld).is_err());
    assert!(s.reparent_branch(mount, s.id("zero"), KeepWorld).is_err());
    for (name, parent) in [
        ("mount", Some("early")),
        ("mount", Some("zero")),
        ("unavailable", None),
        ("unlit", None),
    ] {
        let change = Change::Reparent {
            id: IdText(name.into()),
            parent: parent.map(|p| IdText(p.into())),
        };
        assert!(s.apply(change).is_err());
        assert_eq!(s.stage, original);
        assert!(s.drain().is_empty());
        assert_eq!(s.inspection_revision, rev);
        assert_eq!(s.local_lights().0, lights);
        assert!(s.take_placement_boxes().is_empty());
        assert!(s.save()?.is_empty());
        compare_stage(&s)?;
    }
    Ok(())
}

#[test]
fn indexed_model_leaves_update_ancestors_overlaps_and_saved_layers() -> Result<()> {
    let dir = Scratch::new("placement-siblings");
    let path = fixture(&dir);
    let open = || Scene::read(&path, &Registry::core(), &Overrides::default());
    let mut s = open()?;
    let root = s.id("pivot").unwrap();
    let old = s.id("early").unwrap();
    let original = centre(&s, old)?;
    let item = cube("left", "props", "mount")?;
    let new = item.id.id()?;
    let undo_add = edit(&mut s, Change::Add(item), 1)?;
    let point = centre(&s, new)?;
    assert_eq!(s.pick_placed_at(point)?.unwrap().id, new);
    let (duplicate, other) = s.duplicate_branch(new)?;
    let undo_copy = edit(&mut s, duplicate, 1)?;
    assert_eq!(s.pick_placed_at(point)?.unwrap().id, new.max(other));
    edit(&mut s, undo_copy, 1)?;
    let cover = cube("cover", "other", "mount")?;
    let top = cover.id.id()?;
    let uncover = edit(&mut s, Change::Add(cover), 1)?;
    assert_eq!(s.pick_placed_at(point)?.unwrap().id, top);
    edit(&mut s, uncover, 1)?;
    let delete = s.delete_branch(old)?;
    let undo_delete = edit(&mut s, delete, 1)?;
    assert!(s.hand_targets.contains(&root));
    assert!(s.pick_placed_at(original)?.is_none());
    let movement = Change::Set {
        target: Target::Entity(IdText("pivot".into())),
        kind: "Transform".into(),
        field: "at".into(),
        value: Some(raw("(-2000000.125,54.,2000000.25)")?),
    };
    let undo_move = edit(&mut s, movement, 2)?;
    let moved = centre(&s, new)?;
    assert!(moved[0] < 0 && moved[2] > 0);
    assert!(s.pick_placed_at(point)?.is_none());
    assert_eq!(s.pick_placed_at(moved)?.unwrap().id, new);
    assert_eq!(s.save()?, vec![path.clone()]);
    let reloaded = open()?;
    assert_eq!(reloaded.pick_placed_at(moved)?.unwrap().id, new);
    assert!(reloaded.placed_bounds(old)?.is_none());
    edit(&mut s, undo_move, 2)?;
    let redo_add = edit(&mut s, undo_add, 1)?;
    assert!(!s.hand_targets.contains(&root));
    assert!(s.pick_placed_at(point)?.is_none());
    edit(&mut s, undo_delete, 1)?;
    assert_eq!(s.pick_placed_at(original)?.unwrap().id, old);
    edit(&mut s, redo_add, 1)?;
    assert_eq!(s.pick_placed_at(point)?.unwrap().id, new);
    // The local delete splices out a row before its own parent.
    s.set_target(s.stage.defining_row(s.stage.row("early").unwrap()).0)?;
    let delete = s.delete_branch(old)?;
    let restore = edit(&mut s, delete, 1)?;
    edit(&mut s, restore, 1)?;
    assert_eq!(s.pick_placed_at(original)?.unwrap().id, old);
    Ok(())
}

#[test]
fn placement_validation_precedes_history_ecs_lights_and_live_geometry() -> Result<()> {
    let dir = Scratch::new("placement-validation");
    let path = fixture(&dir);
    for loaded in [false, true] {
        let mut s = Scene::read(&path, &Registry::core(), &Overrides::default())?;
        if loaded {
            s.voxels()?;
        }
        let stage = s.stage.clone();
        let lamps = s.local_lights().0;
        let revision = s.inspection_revision;
        let missing = cube("new", "missing", "mount")?.with(&Light::default())?;
        let bad = Change::SetOff {
            target: Target::Entity(IdText("shelved".into())),
            off: false,
        };
        let mut duplicate = cube("duplicate", "props", "mount")?;
        assert!(duplicate.clone().with(&Transform::default()).is_err());
        duplicate
            .parts
            .0
            .push((Transform::NAME.into(), Fields::of(&Transform::default())?));
        let mut changes = vec![
            Change::Add(missing),
            bad,
            Change::Add(duplicate.clone()),
            Change::Group(vec![
                Change::Add(Record::new("first", "first")),
                Change::Add(duplicate),
            ]),
        ];
        if loaded {
            let mut outside = cube("outside", "props", "mount")?;
            *outside.parts.get_mut(Transform::NAME).unwrap() = Fields::of(&Transform {
                at: [1e20, 0., 0.],
                ..Default::default()
            })?;
            changes.push(Change::Add(outside));
        }
        for change in changes {
            assert!(
                s.apply(change.clone()).is_err(),
                "unexpected success {change:?}, loaded={loaded}"
            );
            assert_eq!(s.stage, stage);
            assert_eq!(s.inspection_revision, revision);
            assert_eq!(s.local_lights().0, lamps);
            assert!(s.take_placement_boxes().is_empty());
            assert!(s.drain().is_empty());
            assert!(s.save()?.is_empty());
            compare_stage(&s)?;
        }
        s.apply(Change::Add(cube("visible", "props", "mount")?))?;
        let id = s.id("visible").unwrap();
        assert_eq!(s.take_placement_boxes().len(), usize::from(loaded));
        assert_eq!(s.pick_placed_at(centre(&s, id)?)?.unwrap().id, id);
        for (name, layer, parent) in [
            ("unused", "props", "inactive"),
            ("hidden", "hidden", "mount"),
        ] {
            let record = cube(name, layer, parent)?;
            let id = record.id.id()?;
            let undo = edit(&mut s, Change::Add(record), 0)?;
            assert!(s.placed_bounds(id)?.is_none());
            assert!(!s.hand_targets.contains(&id));
            edit(&mut s, undo, 0)?;
        }
    }
    Ok(())
}

#[test]
fn scattered_families_preserve_order_live_handles_and_independent_off_states() -> Result<()> {
    let dir = Scratch::new("placement-branches");
    let path = fixture(&dir);
    let open = || Scene::read(&path, &Registry::core(), &Overrides::default());
    let mut s = open()?;
    let other = s.world().by_id(s.id("last").unwrap()).unwrap();
    struct RuntimeOnly(u32);
    s.entities.insert(other, RuntimeOnly(42));
    let mut parent = cube("frame", "props", "mount")?
        .with(&Light::default())?
        .with(&View {
            fov_deg: 76.,
            exposure: 0.6,
        })?;
    let root = parent.id.id()?;
    let mut child = cube("child", "other", "frame")?.with(&Light::default())?;
    let child_id = child.id.id()?;
    let mut hidden = cube("explicitly-off", "props", "frame")?.with(&Light::default())?;
    hidden.off = true;
    let asleep = cube("asleep", "props", "explicitly-off")?;
    let asleep_id = asleep.id.id()?;
    let external = cube("neighbour", "props", "pivot")?.with(&Light::default())?;
    let extra = Record::new("also-external", "View").with(&View::default())?;
    // A file may list a grandchild before its grandparent. Keep two
    // unrelated rows between the rows that one delete will take out.
    parent.tags.push("family".into());
    child.tags.push("lamp".into());
    let changes = vec![asleep, external, child, extra, hidden, parent];
    let undo_insert = edit(
        &mut s,
        Change::Group(changes.into_iter().map(Change::Add).collect()),
        3,
    )?;
    let original = s.stage.clone();
    let child_at = centre(&s, child_id)?;
    let root_at = centre(&s, root)?;
    let lights = s.local_lights().0;
    assert_eq!(s.pick_placed_at(child_at)?.unwrap().id, child_id);
    let (duplicate, copied) = s.duplicate_branch(root)?;
    let undo_copy = edit(&mut s, duplicate, 2)?;
    assert_eq!(s.local_lights().0, lights + 1);
    assert_eq!(s.placed_bounds(root)?, s.placed_bounds(copied)?);
    let redo_copy = edit(&mut s, undo_copy, 2)?;
    assert_eq!(s.stage, original);
    let undo_copy = edit(&mut s, redo_copy, 2)?;
    edit(&mut s, undo_copy, 2)?;
    let delete = s.delete_branch(root)?;
    let restore = edit(&mut s, delete, 2)?;
    assert!(s.id("frame").is_none());
    assert!(s.pick_placed_at(child_at)?.is_none());
    assert!(s.pick_placed_at(root_at)?.is_none());
    let delete = edit(&mut s, restore, 2)?;
    assert_eq!(s.stage, original);
    assert_eq!(s.pick_placed_at(child_at)?.unwrap().id, child_id);
    let restore = edit(&mut s, delete, 2)?;
    edit(&mut s, restore, 2)?;
    assert_eq!(s.stage, original);
    let disable = s.delete_branch(s.id("mount").unwrap())?;
    let enable = edit(&mut s, disable, 3)?;
    assert!(s.placed_bounds(child_id)?.is_none());
    assert!(s.placed_bounds(asleep_id)?.is_none());
    assert!(!s.hand_targets.contains(&root));
    assert_eq!(s.save()?, vec![path.clone()]);
    let reopened = open()?;
    assert_eq!(reopened.stage, s.stage);
    assert!(reopened.placed_bounds(child_id)?.is_none());
    edit(&mut s, enable, 3)?;
    assert!(s.placed_bounds(asleep_id)?.is_none());
    assert_eq!(s.stage, original);
    assert_eq!(s.world().get::<RuntimeOnly>(other).unwrap().0, 42);
    s.save()?;
    assert_eq!(open()?.pick_placed_at(child_at)?.unwrap().id, child_id);
    edit(&mut s, undo_insert, 3)?;
    assert!(s.id("child").is_none());
    assert!(s.world().get::<RuntimeOnly>(other).is_some());
    Ok(())
}

#[test]
fn bad_last_member_does_not_publish_any_of_the_branch() -> Result<()> {
    let dir = Scratch::new("placement-branch-errors");
    let path = fixture(&dir);
    let mut s = Scene::read(&path, &Registry::core(), &Overrides::default())?;
    let source = s.voxels()?;
    let stage = s.stage.clone();
    let lights = s.local_lights().0;
    let version = s.inspection_revision;
    let valid = cube("frame", "props", "mount")?.with(&Light::default())?;
    let mut invalid = cube("child", "props", "frame")?;
    *invalid.parts.get_mut(Transform::NAME).unwrap() = Fields::of(&Transform {
        at: [1e22, 0., 0.],
        ..Default::default()
    })?;
    let mut bad_light = cube("child", "props", "frame")?;
    bad_light = bad_light.with(&Light {
        radius_m: -1.,
        ..Default::default()
    })?;
    let mut bad_view = cube("child", "props", "frame")?.with(&View::default())?;
    bad_view.off = true;
    bad_view
        .parts
        .get_mut(View::NAME)
        .unwrap()
        .set("exposure", crate::file::raw("\"invalid\"")?);
    for broken in [
        invalid,
        bad_light,
        bad_view,
        cube("child", "absent", "frame")?,
        valid.clone(),
    ] {
        let command = Change::Group(vec![Change::Add(valid.clone()), Change::Add(broken)]);
        assert!(s.apply(command).is_err());
        assert_eq!(s.stage, stage);
        assert_eq!(s.local_lights().0, lights);
        assert_eq!(s.inspection_revision, version);
        assert!(Arc::ptr_eq(&source, &s.voxels()?));
        assert!(s.take_placement_boxes().is_empty());
        assert!(s.drain().is_empty());
        assert!(s.save()?.is_empty());
        compare_stage(&s)?;
    }
    // Reactivation must preflight every descendant before removing an override.
    let mut inactive = valid;
    inactive.off = true;
    let child = cube("child", "absent", "frame")?;
    edit(
        &mut s,
        Change::Group(vec![Change::Add(inactive), Change::Add(child)]),
        0,
    )?;
    s.save()?;
    let overlay = dir.file(
        "enable.ron",
        r#"(format:1,name:"enable",role:Scene,layers:[File("top.ron")])"#,
    );
    let mut s = Scene::read(&overlay, &Registry::core(), &Overrides::default())?;
    s.voxels()?;
    let before = s.stage.clone();
    assert!(s
        .apply(Change::SetOff {
            target: Target::Entity(IdText("frame".into())),
            off: false
        })
        .is_err());
    assert_eq!(s.stage, before);
    assert!(s.drain().is_empty());
    assert!(s.take_placement_boxes().is_empty());
    assert!(s.save()?.is_empty());
    compare_stage(&s)
}

#[test]
fn worker_asset_index_captures_unsaved_rows_and_keeps_its_own_revision() -> Result<()> {
    let dir = Scratch::new("scan-placements");
    let path = fixture(&dir);
    let mut scene = Scene::read(&path, &Registry::core(), &Overrides::default())?;
    let undo = scene.apply(Change::Add(cube("local", "props", "mount")?))?;
    let scan = scene.plan_asset_index();
    let authored = scene.asset_index()?.affected_by("model", "cube");
    scene.apply(undo)?;
    let index = std::thread::spawn(move || scan.run()).join().unwrap()?;
    assert_eq!(index.affected_by("model", "cube"), authored);
    let local = IdText("local".into());
    assert!(authored.entities.contains(&local));
    assert!(!scene
        .asset_index()?
        .affected_by("model", "cube")
        .entities
        .contains(&local));
    Ok(())
}
