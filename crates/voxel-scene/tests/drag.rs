//! Drag an ancestor of an imported model with the same two sources a streamer retains.
use anyhow::Result;
use std::path::Path;
use voxel_engine::place::VoxelBox;
use voxel_engine::stream::TreeDesc;
use voxel_scene::kinds::Transform;
use voxel_scene::{
    Change, Cost, Fields, IdText, OpenOptions, Overrides, Project, Registry, Scene, Target,
};

fn material(tree: &TreeDesc, at: [f64; 3]) -> u8 {
    let cell: [i64; 3] = std::array::from_fn(|a| {
        (at[a] * tree.units_per_m + tree.offset[a]).floor() as i64 + tree.corner[a]
    });
    let lo = cell.map(|v| v.div_euclid(4) * 4);
    let bit = (cell[0] - lo[0] + 4 * (cell[1] - lo[1]) + 16 * (cell[2] - lo[2])) as usize;
    let mut mats = [0; 64];
    let mask = tree.source.sample_block(lo, 1, &mut mats, &mut [0.; 3]);
    if mask & (1 << bit) != 0 {
        return mats[bit];
    }
    let buried = tree.source.buried(lo, 1, &mut mats);
    if buried & (1 << bit) != 0 {
        mats[bit]
    } else {
        0
    }
}

#[test]
fn ancestor_drag_updates_both_live_sources_and_rejects_bad_child_geometry() -> Result<()> {
    let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let registry = Registry::core();
    let mut scene = Scene::read(
        &project.scene("yard-import"),
        &registry,
        &Overrides::default(),
    )?;
    let parent = IdText("rig".into());
    let child = IdText("imported.arch".into());
    scene.apply(Change::Add(ron::from_str(
        r#"(id:"rig",parts:{"Transform":()})"#,
    )?))?;
    scene.apply(Change::Reparent {
        id: child.clone(),
        parent: Some(parent.clone()),
    })?;
    scene.apply(Change::Reparent {
        id: IdText("lantern".into()),
        parent: Some(parent.clone()),
    })?;
    let version = scene.effects_version();
    let lantern = scene.effects().emitters[0].pos;
    scene.drain();
    let dir = std::env::temp_dir().join(format!("longvoxel-drag-windows-{}", std::process::id()));
    let (built, _) = scene.build_streamed_voxels(&OpenOptions {
        cache_dir: dir.clone(),
        gen_angle: 0.005,
        quick: None,
    })?;
    let start = [511.125, 32.375, 506.625];
    let old = VoxelBox {
        lo: [8176, 512, 8096],
        hi: [8191, 535, 8107],
    };
    let shifted = VoxelBox {
        lo: [8224, 576, 8064],
        hi: [8239, 599, 8075],
    };
    let end = [start[0] + 3., start[1] + 4., start[2] - 2.];
    let bytes = |at| {
        built
            .trees
            .iter()
            .map(|t| material(t, at))
            .collect::<Vec<_>>()
    };
    assert_eq!(bytes(start), [2, 2]);
    assert_eq!(bytes(end), [0, 0]);
    scene.take_placement_boxes();
    let movement = Transform {
        at: [3., 4., -2.],
        ..Default::default()
    };
    let undo = scene.apply(Change::SetPart {
        target: Target::Entity(parent.clone()),
        kind: "Transform".into(),
        fields: Some(Fields::of(&movement)?),
    })?;
    assert_eq!(scene.take_placement_boxes(), [old, shifted]);
    let costs = scene.drain();
    assert!(costs.contains(&Cost::Boxes) && costs.contains(&Cost::Effects));
    assert_eq!(scene.effects_version(), version + 1);
    let moved_lantern: [f64; 3] = std::array::from_fn(|a| lantern[a] + movement.at[a]);
    assert_eq!(scene.effects().emitters[0].pos, moved_lantern);
    assert_eq!(bytes(start), [0, 0]);
    assert_eq!(bytes(end), [2, 2]);
    let new_cell = end.map(|v| (v * 16.).floor() as i64);
    assert_eq!(scene.pick_placed_at(new_cell)?.unwrap().id, child.id()?);
    let invalid = Transform {
        scale: -1.,
        ..movement.clone()
    };
    assert!(scene.set(parent.id()?, &invalid).is_err());
    assert!(scene
        .apply(Change::SetPart {
            target: Target::Entity(parent.clone()),
            kind: "Transform".into(),
            fields: Some(Fields::of(&invalid)?)
        })
        .is_err());
    assert!(scene.take_placement_boxes().is_empty());
    assert_eq!(bytes(end), [2, 2]);
    assert_eq!(scene.effects_version(), version + 1);
    scene.apply(undo)?;
    assert_eq!(scene.effects().emitters[0].pos, lantern);
    assert_eq!(scene.take_placement_boxes(), [shifted, old]);
    assert_eq!(bytes(start), [2, 2]);
    assert_eq!(bytes(end), [0, 0]);
    assert_eq!(
        scene
            .stage()
            .placed(scene.stage().row(&parent.0).unwrap())
            .at,
        [0.; 3]
    );
    scene.drain();
    scene.set(parent.id()?, &movement)?;
    assert_eq!(scene.effects().emitters[0].pos, moved_lantern);
    let costs = scene.drain();
    assert!(costs.contains(&Cost::Boxes) && costs.contains(&Cost::Effects));
    assert_eq!(bytes(end), [2, 2]);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn first_layer_and_its_undo_reach_existing_near_far_and_collision_readers() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("longvoxel-first-list-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let file = dir.join("flat.scene.ron");
    std::fs::write(
        &file,
        r#"(format:1,name:"first",role:Scene,defs:{
        "world":{"main":(voxel_m:0.0625,depth:4,far:Some((voxel_m:0.25,depth:4)))},
        "material":{"turf":(id:1,look:Hard(albedo:(0.1,0.3,0.1))),"stone":(id:2,look:Hard(albedo:(0.5,0.5,0.5)))},
        "model":{"cube":(from:Made(by:"core:box",with:(size:(32,32,32),material:"stone")))},
        "layer":{"ground":(is:Generator(kind:"core:flat",with:(top_m:3.0,surface:"turf",depth_m:0.5,under:"stone"))),"paint":(is:Edits(store:"paint.edits"))}
    },entities:[(id:"start",parts:{"Transform":(at:(4.0,5.0,4.0)),"View":(fov_deg:60.0),"Spawn":()})])"#,
    )?;
    let open = || Scene::read(&file, &Registry::core(), &Overrides::default());
    let opt = OpenOptions {
        cache_dir: dir.clone(),
        gen_angle: 0.02,
        quick: None,
    };
    let mut scene = open()?;
    let (live, dirty) = scene.build_streamed_voxels(&opt)?;
    assert!(dirty.is_empty());
    let voxels = scene.voxels()?;
    let mut collision = scene.character_world()?.0;
    let probe = [8.25, 3.625, 8.25];
    let fine = probe.map(|m: f64| (m * 16.).floor() as i64);
    let bytes = |s: &voxel_scene::Built| {
        s.trees
            .iter()
            .map(|t| material(t, probe))
            .collect::<Vec<_>>()
    };
    assert_eq!(bytes(&live), [0, 0]);
    assert_eq!(collision.at(fine).1, 0);
    let cache = scene.cache_key("near", opt.gen_angle);
    let definition = Change::Define {
        kind: "layer".into(),
        name: "placed".into(),
        fields: ron::from_str("(is:Placed(by:List))")?,
    };
    let row = Change::Add(ron::from_str(
        r#"(id:"object",parts:{"Transform":(at:(8.0,3.0,8.0)),"Placed":(layer:"placed",model:"cube")})"#,
    )?);
    let bad = Change::Add(ron::from_str(
        r#"(id:"bad",parts:{"Transform":(at:(8.0,3.0,8.0)),"Placed":(layer:"other",model:"cube")})"#,
    )?);
    let failed = scene.apply(Change::Group(vec![definition.clone(), bad]));
    assert!(failed.is_err());
    assert!(scene.take_placement_boxes().is_empty());
    assert_eq!(bytes(&live), [0, 0]);
    let undo = scene.apply(Change::Group(vec![definition, row]))?;
    let expected = VoxelBox {
        lo: [112, 48, 112],
        hi: [143, 79, 143],
    };
    let observe =
        |scene: &mut Scene, collision: &mut voxel_sim::voxels::WorldVoxels, mat| -> Result<()> {
            let boxes = scene.take_placement_boxes();
            assert_eq!(boxes, [expected]);
            collision.forget(boxes[0].lo, boxes[0].hi);
            assert_eq!(bytes(&live), [mat, mat]);
            assert_eq!(collision.at(fine).1, mat);
            assert_eq!(scene.pick_placed_at(fine)?.is_some(), mat != 0);
            assert!(std::sync::Arc::ptr_eq(&voxels, &scene.voxels()?));
            assert!(!scene.drain().contains(&Cost::World));
            assert_eq!(scene.cache_key("near", opt.gen_angle), cache);
            Ok(())
        };
    observe(&mut scene, &mut collision, 2)?;
    let redo = scene.apply(undo)?;
    observe(&mut scene, &mut collision, 0)?;
    scene.apply(redo)?;
    observe(&mut scene, &mut collision, 2)?;
    // The layer existed before the tool appended the list. Its paint remains the strongest voxel.
    let undo_paint = scene.apply(Change::Voxels {
        layer: "paint".into(),
        material: "turf".into(),
        brush: voxel_engine::edit::Shape::Box {
            lo: expected.lo,
            hi: expected.hi,
        },
    })?;
    assert_eq!(bytes(&live), [1, 1]);
    assert!(scene.pick_placed_at(fine)?.is_none());
    scene.apply(undo_paint)?;
    scene.take_placement_boxes();
    assert_eq!(bytes(&live), [2, 2]);
    scene.save()?;
    let reopened = open()?;
    let (reloaded, dirty) = reopened.build_streamed_voxels(&opt)?;
    assert_eq!(dirty, [expected]);
    assert_eq!(reopened.id("object"), scene.id("object"));
    assert_eq!(bytes(&reloaded), [2, 2]);
    assert_eq!(reopened.character_world()?.0.at(fine).1, 2);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
