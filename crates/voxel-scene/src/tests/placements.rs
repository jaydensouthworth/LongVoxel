//! Structural placement edits must update the already connected voxel source.
use super::*;
use crate::kinds::{Placed, Rot};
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
    assert_eq!(scene.take_placement_boxes().len(), boxes);
    assert!(Arc::ptr_eq(&source, &scene.voxels()?));
    assert_eq!(scene.world().by_id(other), handle);
    compare_stage(scene)?;
    Ok(undo)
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
