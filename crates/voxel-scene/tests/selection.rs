//! A marquee can include parents, children and stale or repeated IDs.
use anyhow::Result;
use glam::{DQuat, DVec3};
use std::path::Path;
use voxel_scene::{
    file::raw, kinds::Transform, Change, Id, IdText, Overrides, Registry, Scene,
    SelectionTransform, Target, WorldTransform,
};

fn gates() -> Result<Scene> {
    Scene::read(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/scenes/waystation/waystation.scene.ron"),
        &Registry::core(),
        &Overrides::default(),
    )
}

fn pose(s: &Scene, name: &str) -> WorldTransform {
    s.stage().placed(s.stage().row(name).unwrap())
}

fn check(s: &Scene) -> Result<()> {
    let rebuilt = Scene::of(s.stack().clone(), &Registry::core(), &Overrides::default())?;
    assert_eq!(s.stage(), rebuilt.stage());
    let expected = rebuilt.spatial()?;
    let index = s.spatial()?;
    assert_eq!(index.len(), expected.len());
    for (row, r) in s.stage().entities().iter().enumerate() {
        let id = s.stage().id(row);
        assert_eq!(
            s.world()
                .get::<WorldTransform>(s.world().by_id(id).unwrap())
                .as_deref(),
            Some(&s.stage().placed(row))
        );
        assert_eq!(
            s.typed::<Transform>(id).as_deref(),
            rebuilt.typed::<Transform>(id).as_deref()
        );
        assert_eq!(index.bounds(id), expected.bounds(id), "{}", r.id);
        assert_eq!(s.placed_bounds(id)?, rebuilt.placed_bounds(id)?);
    }
    assert_eq!(s.local_lights().1, rebuilt.local_lights().1);
    Ok(())
}

fn set(id: &str, field: &str, value: &str) -> Result<Change> {
    Ok(Change::Set {
        target: Target::Entity(IdText(id.into())),
        kind: "Transform".into(),
        field: field.into(),
        value: Some(raw(value)?),
    })
}

#[test]
fn nested_roots_use_world_space_once_and_keep_override_order() -> Result<()> {
    let mut s = gates()?;
    let ids = [
        "first/lamp/light",
        "third/lamp/light",
        "second/west",
        "first",
        "first",
        "second/west",
    ]
    .map(|id| s.id(id).unwrap());
    assert_eq!(s.selection_roots(&ids)?, [ids[1], ids[2], ids[3]]);
    let delta = SelectionTransform {
        pivot: DVec3::new(30., 8., 32.),
        translation: DVec3::new(5., 2., -7.),
        rotation: DQuat::from_rotation_y(0.321),
        scale: 1.125,
    };
    let before = s.stack().layers().to_vec();
    let names = [
        "first",
        "first/lamp/glass",
        "first/lamp/light",
        "second/west",
        "third/lamp/light",
    ];
    let positions = names.map(|n| DVec3::from(pose(&s, n).at));
    let light = (*s.typed::<Transform>(ids[0]).unwrap()).clone();
    check(&s)?;
    s.drain();
    s.take_placement_boxes();
    let revision = s.inspection_revision();
    let change = s.transform_selection(&ids, delta)?;
    let undo = s.apply(change)?;
    assert_eq!(s.inspection_revision(), revision + 1);
    assert!(!s.take_placement_boxes().is_empty());
    for (name, p) in names.into_iter().zip(positions) {
        let expected =
            delta.pivot + delta.translation + delta.rotation * ((p - delta.pivot) * delta.scale);
        let current = DVec3::from(pose(&s, name).at);
        assert!(
            expected.distance(current) < 1e-5,
            "{name} {expected:?} {current:?}"
        );
    }
    assert_eq!(s.typed::<Transform>(ids[0]).as_deref(), Some(&light));
    let after = s.stack().layers().to_vec();
    check(&s)?;
    let redo = s.apply(undo)?;
    assert_eq!(s.stack().layers(), before);
    check(&s)?;
    let back = s.apply(redo)?;
    assert_eq!(s.stack().layers(), after);
    check(&s)?;
    s.apply(back)?;
    assert_eq!(s.stack().layers(), before);
    check(&s)
}

#[test]
fn translating_keeps_sparse_inheritance_and_long_range_rotation_keeps_precision() -> Result<()> {
    let mut s = gates()?;
    let names = ["first/lamp/glass", "third/lamp/glass"];
    let ids = names.map(|n| s.id(n).unwrap());
    let before = names.map(|n| DVec3::from(pose(&s, n).at));
    let shift = DVec3::new(2_000_000., 0., -2_000_000.);
    let undo = s.apply(s.transform_selection(
        &ids,
        SelectionTransform {
            translation: shift,
            ..Default::default()
        },
    )?)?;
    let layer = &s.stack().layers()[s.stack().target()];
    for (name, p) in names.into_iter().zip(before) {
        let fields = layer
            .over
            .entities
            .get(name)
            .unwrap()
            .parts
            .get("Transform")
            .unwrap();
        assert_eq!(fields.0.len(), 1);
        assert!(fields.get("at").is_some());
        assert!(DVec3::from(pose(&s, name).at).distance(p + shift) < 1e-8);
    }
    check(&s)?;
    let turn = DQuat::from_rotation_y(0.36712519861);
    let rotate = s.transform_selection(
        &ids,
        SelectionTransform {
            rotation: turn,
            ..Default::default()
        },
    )?;
    let revert = s.apply(rotate)?;
    for (name, p) in names.into_iter().zip(before) {
        assert!(DVec3::from(pose(&s, name).at).distance(turn * (p + shift)) < 1e-8);
    }
    check(&s)?;
    s.apply(revert)?;
    s.apply(undo)?;
    check(&s)
}

#[test]
fn linked_copy_and_delete_skip_repeated_children_and_retain_order() -> Result<()> {
    let mut s = gates()?;
    let before = s.stack().layers().to_vec();
    let count = s.stage().entities().len();
    let ids = ["second", "first/west", "first", "first/lamp", "second"].map(|n| s.id(n).unwrap());
    let (duplicate, copies) = s.duplicate_selection(&ids)?;
    assert_eq!(copies.len(), 2);
    let remove = s.apply(duplicate)?;
    assert_eq!(s.stage().entities().len(), count + 28);
    for (copy, original) in copies.iter().zip(["second", "first"]) {
        let name = &s.id_text(*copy).unwrap().0;
        assert_eq!(pose(&s, name), pose(&s, original));
        assert!(s.id(&format!("{name}/lamp/light")).is_some());
    }
    check(&s)?;
    let after = s.stack().layers().to_vec();
    let restore = s.apply(s.delete_selection(&copies)?)?;
    assert_eq!(s.stack().layers(), before);
    check(&s)?;
    s.apply(restore)?;
    assert_eq!(s.stack().layers(), after);
    check(&s)?;
    s.apply(remove)?;
    assert_eq!(s.stack().layers(), before);
    check(&s)
}

#[test]
fn a_failed_last_transform_leaves_the_live_group_untouched() -> Result<()> {
    let mut s = gates()?;
    check(&s)?;
    let before = s.stack().layers().to_vec();
    let revision = s.inspection_revision();
    let versions = (s.local_lights().0, s.effects_version());
    s.take_placement_boxes();
    s.drain();
    let selected = [s.id("first").unwrap(), s.id("second").unwrap()];
    for invalid in [
        SelectionTransform {
            translation: DVec3::NAN,
            ..Default::default()
        },
        SelectionTransform {
            rotation: DQuat::from_xyzw(0., 0., 0., 0.),
            ..Default::default()
        },
        SelectionTransform {
            scale: 0.,
            ..Default::default()
        },
    ] {
        assert!(s.transform_selection(&selected, invalid).is_err());
    }
    assert!(s.duplicate_selection(&[selected[0], Id(9)]).is_err());
    assert!(s.delete_selection(&[selected[0], Id(9)]).is_err());
    for bad in [
        set("second", "scale", "0.")?,
        set("second", "rot", "Invalid")?,
        set("second", "invalid", "0.")?,
    ] {
        let group = Change::Group(vec![
            set("first", "at", "(1.,2.,3.)")?,
            set("third/west", "at", "(3.,2.,1.)")?,
            bad,
        ]);
        assert!(s.apply(group).is_err());
        check(&s)?;
        assert_eq!(s.stack().layers(), before);
        assert!(s.stack().dirty().is_empty());
        assert_eq!(s.inspection_revision(), revision);
        assert_eq!((s.local_lights().0, s.effects_version()), versions);
        assert!(s.take_placement_boxes().is_empty());
        assert!(s.drain().is_empty());
    }
    s.apply(s.transform_selection(&selected, Default::default())?)?;
    assert!(s.stack().dirty().is_empty());
    assert_eq!(s.inspection_revision(), revision);
    Ok(())
}

#[test]
fn an_explicit_child_edit_in_the_same_batch_is_composed_in_parent_order() -> Result<()> {
    let mut s = gates()?;
    let before = s.stack().layers().to_vec();
    let undo = s.apply(Change::Group(vec![
        set("first/lamp/glass", "at", "(1.,0.,1.)")?,
        set("first", "at", "(212.,8.,41.)")?,
    ]))?;
    check(&s)?;
    s.apply(undo)?;
    assert_eq!(s.stack().layers(), before);
    check(&s)
}

#[test]
fn arrange_linked_roots_and_dissolve_under_a_rotated_parent() -> Result<()> {
    use voxel_scene::ReparentMode::KeepWorld;
    let mut s = gates()?;
    let a = s.id("first").unwrap();
    let b = s.id("second").unwrap();
    let c = s.id("third").unwrap();
    let lamp = s.id("first/lamp/light").unwrap();
    let ids = [a,lamp,b,a];
    s.apply(s.reparent_selection(&ids,Some(c),KeepWorld)?)?;
    assert!(s.reparent_selection(&[b,c],Some(lamp),KeepWorld).is_err());
    assert!(s.reparent_selection(&ids,Some(c),KeepWorld).is_err());
    let orig = s.stack().layers().to_vec();
    let names = ["first","second","first/lamp/light","third"];
    let world = names.map(|n|pose(&s,n));
    let pivot = DVec3::new(29., 10., 32.);
    let (make, group) = s.group_selection(&ids,"Gate pair",pivot)?;
    let undo = s.apply(make)?;
    let grouped = s.stack().layers().to_vec();
    let row = s.row_of(group).unwrap();
    assert_eq!(s.stage().entities()[row].parent.as_ref().unwrap().0,"third");
    assert!(DVec3::from(s.stage().placed(row).at).abs_diff_eq(pivot,1e-8));
    assert_eq!(s.stage().child_rows(Some(row)).len(),2);
    assert!(s.ungroup(a).is_err());
    let verify = |s:&Scene| -> Result<()> {
        for (n,original) in names.into_iter().zip(world) {
            let after = pose(s,n);
            assert!(DVec3::from(original.at).abs_diff_eq(after.at.into(),1e-5),"{n}");
            assert!(original.rot.dot(after.rot).abs() > 0.99999);
            assert!((original.scale-after.scale).abs() < 1e-6);
        }
        check(s)
    };
    verify(&s)?;
    let (remove, children) = s.ungroup(group)?;
    assert_eq!(children,[a,b]);
    let regroup = s.apply(remove)?;
    assert!(s.row_of(group).is_none());
    verify(&s)?;
    s.apply(regroup)?;
    assert_eq!(s.stack().layers(),grouped);
    verify(&s)?;
    s.apply(undo)?;
    assert_eq!(s.stack().layers(),orig);
    verify(&s)
}
