use super::*;
use crate::kinds::{ModelDef, ModelRef, Placed, Rot};
use std::{fs, sync::Arc};

fn project(dir: &Scratch) -> PathBuf {
    dir.file(
        "project.ron",
        r#"(format:1,name:"test",scenes:".",cache:"cache")"#,
    );
    dir.file(
        "base.ron",
        r#"(format:1,name:"base",role:Layer,
        defs:{"world":{"frame":(depth:5,block:16,voxel_m:0.0625)},
            "material":{"rock":(id:1,look:Hard(albedo:(0.3,0.3,0.3))),
                       "clay":(id:2,look:Hard(albedo:(0.5,0.2,0.3)))},
            "model":{"builtin":(from:Made(by:"core:box",with:(size:(4,4,4),material:"rock")))},
            "layer":{"floor":(is:Generator(kind:"core:flat",with:(surface:"rock"))),
                     "props":(is:Placed(by:List))}},
        entities:[(id:"start",parts:{"Spawn":(),"View":()})])"#,
    );
    dir.file("art/trim finish.mtl", "newmtl clay\n");
    shape(dir, "0.25");
    dir.file(
        "main/entry.ron",
        r#"(format:1,name:"main",role:Scene,layers:[File("../base.ron")])"#,
    )
}

fn shape(dir: &Scratch, x: &str) -> PathBuf {
    dir.file(
        "art/trim.obj",
        &format!("mtllib trim finish.mtl\nv 0 0 0\nv {x} 0 0\nv 0 0.25 0\nusemtl clay\nf 1 2 3\n"),
    )
}

fn read(path: &Path) -> Result<Scene> {
    Scene::read(path, &Registry::core(), &Overrides::default())
}

fn prop(id: &str, disabled: bool) -> Result<Change> {
    let mut p = Record::new(id, "Trim")
        .with(&Transform {
            at: [2000000.25, 50., -2000000.75],
            rot: Rot::Yaw(37.),
            scale: 1.,
        })?
        .with(&Placed {
            layer: "props".into(),
            model: "trim".into(),
        })?;
    p.off = disabled;
    Ok(Change::Add(p))
}

#[test]
fn revision_updates_attached_voxels_and_undo_redo_keep_ids_and_paths() -> Result<()> {
    let dir = Scratch::new("model-revision");
    let path = project(&dir);
    let mut s = read(&path)?;
    let voxels = s.voxels()?;
    let plan = s.plan_model_import(Path::new("../art/trim.obj"), "rock", None)?;
    let first = s.commit_model_import(plan.run()?)?;
    assert_eq!(first.name, "trim");
    let bytes = fs::read(&first.path)?;
    let mut metadata = s.model_source("trim")?.unwrap();
    assert!(!metadata.needs_reimport());
    assert_eq!(metadata.inputs.len(), 2);
    assert_eq!(metadata.fallback, "rock");
    let mtl = dir.0.join("art/trim finish.mtl");
    assert_eq!(s.models_using_source(&mtl)?, vec!["trim"]);
    fs::write(&mtl, "newmtl clay\n#edited")?;
    assert_eq!(metadata.changed_inputs(), vec![mtl.as_path()]);
    fs::write(&mtl, "newmtl clay\n")?;
    s.apply(Change::Group(vec![
        prop("piece", false)?,
        prop("disabled", true)?,
    ]))?;
    let id = s.id("piece").unwrap();
    let assets = s.asset_index()?;
    let impacted = assets.affected_by_file(&mtl);
    assert!(impacted
        .definitions
        .contains(&crate::assets::Asset::new("model", "trim")));
    assert_eq!(
        impacted.entities,
        ["piece", "disabled"].map(|s| IdText(s.into())).into()
    );
    assert_eq!(assets.affected_by_file(&first.path), impacted);
    assert_eq!(
        assets.affected_by_file(&first.path.with_extension("source.ron")),
        impacted
    );
    let before = s.placed_bounds(id)?.unwrap();
    let pose = s.stage().placed(s.row_of(id).unwrap());
    assert_eq!(
        s.model_users("trim")?.placements,
        vec![id, s.id("disabled").unwrap()]
    );
    s.take_placement_boxes();
    s.drain();
    let job = s.plan_model_reimport("trim")?.run()?;
    assert!(s.commit_model_import(job)?.undo.is_none());
    assert!(s.drain().is_empty());
    assert!(!dir.0.join("main/imports/trim-rev1").exists());
    let source = shape(&dir, "0.75");
    assert_eq!(metadata.changed_inputs(), vec![source.as_path()]);
    let job = s.plan_model_reimport("trim")?.run()?;
    let second = s.commit_model_import(job)?;
    assert_eq!(second.name, "trim");
    assert_ne!(second.path, first.path);
    assert!(Arc::ptr_eq(&voxels, &s.voxels()?));
    assert!(s.drain().contains(&Cost::Boxes));
    assert!(!s.take_placement_boxes().is_empty());
    let after = s.placed_bounds(id)?.unwrap();
    assert!(after.hi[0] - after.lo[0] > before.hi[0] - before.lo[0]);
    assert_eq!(s.stage().placed(s.row_of(id).unwrap()), pose);
    assert_eq!(s.placed_model_grid(id)?.unwrap().size, second.grid.size);
    let redo = s.apply(second.undo.unwrap())?;
    assert_eq!(s.placed_bounds(id)?.unwrap(), before);
    assert!(s.model_source("trim")?.unwrap().needs_reimport());
    s.apply(redo)?;
    assert_eq!(s.placed_bounds(id)?.unwrap(), after);
    assert_eq!(fs::read(&first.path)?, bytes);
    s.save()?;
    let metadata_path = second.path.with_extension("source.ron");
    assert!(!fs::read_to_string(&metadata_path)?.contains(dir.0.to_str().unwrap()));
    drop(s);
    let moved = Scratch::new("model-moved");
    fs::rename(&dir.0, moved.0.join("project"))?;
    let entry = moved.0.join("project/main/entry.ron");
    let mut s = read(&entry)?;
    metadata = s.model_source("trim")?.unwrap();
    assert_eq!(metadata.source, moved.0.join("project/art/trim.obj"));
    assert!(!metadata.needs_reimport());
    fs::remove_file(&metadata.source)?;
    assert!(metadata.needs_reimport());
    assert!(s.plan_model_reimport("trim")?.run().is_err());
    assert_eq!(s.placed_bounds(id)?.unwrap(), after);
    fs::remove_file(
        moved
            .0
            .join("project/main/imports/trim-rev1/model.source.ron"),
    )?;
    s = read(&entry)?;
    assert!(s.model_source("trim")?.is_none());
    assert_eq!(s.placed_bounds(id)?.unwrap(), after);
    Ok(())
}

#[test]
fn two_workers_cancel_and_stale_results_do_not_overwrite_a_live_revision() -> Result<()> {
    let dir = Scratch::new("model-race");
    let path = project(&dir);
    let mut s = read(&path)?;
    let source = dir.0.join("art/trim.obj");
    let old = s.plan_model_import(&source, "rock", None)?.run()?;
    let asset = s.commit_model_import(old)?;
    let parent = asset.path.parent().unwrap().parent().unwrap();
    assert!(s
        .plan_model_import(&source, "rock", Some("builtin"))
        .is_err());
    shape(&dir, "0.75");
    drop(s.plan_model_reimport("trim")?.run()?);
    assert!(!parent.join("trim-rev1").exists());
    let stale = s.plan_model_reimport("trim")?.run()?;
    shape(&dir, "0.90");
    let fresh = s.plan_model_reimport("trim")?.run()?;
    let current = s.commit_model_import(fresh)?;
    assert!(s.commit_model_import(stale).is_err());
    assert!(!parent.join("trim-rev1").exists());
    assert!(current.path.is_file() && asset.path.is_file());
    let job = s.plan_model_import(&source, "clay", Some("trim"))?.run()?;
    s.set_target(0)?;
    assert!(s.commit_model_import(job).is_err());
    assert!(!parent.join("trim-rev1").exists());
    assert!(s.plan_model_reimport("trim").is_err());
    s.set_target(1)?;
    let collision = s.plan_model_import(&source, "rock", None)?.run()?;
    s.apply(Change::Define {
        kind: "model".into(),
        name: "trim-2".into(),
        fields: Fields::of(&ModelDef {
            from: ModelRef::File(asset.path.clone()),
        })?,
    })?;
    assert!(s.commit_model_import(collision).is_err());
    assert!(!parent.join("trim-2").exists());
    assert!(!s.model_source("trim")?.unwrap().needs_reimport());
    Ok(())
}

#[test]
fn reimport_legacy_recipe_in_an_overlay_updates_actors_and_dependencies() -> Result<()> {
    let dir = Scratch::new("overlay-rig");
    let entry = project(&dir);
    let recipe = dir.file(
        "art/trim.import.ron",
        r#"(
        format:1,source:"trim.obj",voxel_size:0.0625,
        materials:{"clay":"rock"},pivot:Some((0.,0.,0.)),
    )"#,
    );
    let reg = Registry::core();
    let mut s = read(&entry)?;
    let path = crate::import::model(&recipe, s.stack(), &reg)?;
    let original = fs::read(&path)?;
    let base = dir.file(
        "main/rig.ron",
        r#"(format:1,name:"actors",role:Layer,layers:[File("../base.ron")],
        defs:{"model":{"trim":(from:File("../art/trim.lvm"))},
            "rig":{"robot":(parts:[(name:"arm",model:"trim")],
                           clips:{"idle":(seconds:1.,tracks:{})})}},
        entities:[(id:"actor",parts:{"Animated":(rig:"robot",clip:"idle")}),
            (id:"parked",off:true,parts:{"Animated":(rig:"robot",clip:"idle")})])"#,
    );
    let base_bytes = fs::read(&base)?;
    let top = dir.file(
        "edit/entry.ron",
        r#"(format:1,name:"main",role:Scene,layers:[File("../main/rig.ron")])"#,
    );
    s = read(&top)?;
    let users = s.model_users("trim")?;
    let affected = s.asset_index()?.affected_by_file(&recipe);
    assert!(affected
        .definitions
        .contains(&crate::assets::Asset::new("rig", "robot")));
    assert_eq!(
        affected.entities,
        ["actor", "parked"].map(|s| IdText(s.into())).into()
    );
    assert!(users.layers.is_empty() && users.placements.is_empty());
    assert_eq!(users.rigs, vec!["robot"]);
    assert_eq!(
        users.actors,
        vec![s.id("actor").unwrap(), s.id("parked").unwrap()]
    );
    let old = s.animations()?;
    let before = old.model_sizes().next().unwrap().1;
    let legacy = s.model_source("trim")?.unwrap();
    assert_eq!(legacy.source, recipe);
    assert!(legacy.needs_reimport());
    assert_eq!(s.models_using_source(&recipe)?, vec!["trim"]);
    shape(&dir, "0.75");
    let job = s.plan_model_reimport("trim")?.run()?;
    let (key, grid) = job.replacement().unwrap();
    assert_eq!(key, "trim");
    assert_ne!(before, grid.size);
    let imported = s.commit_model_import(job)?;
    assert!(s.drain().contains(&Cost::Rig));
    let after = s.preview_animations()?;
    assert_eq!(after.model_sizes().next().unwrap().1, grid.size);
    assert_eq!(after.actors.len(), 1);
    let meta = s.model_source("trim")?.unwrap();
    assert_eq!(meta.inputs.len(), 3);
    assert!(meta.fallback.is_empty());
    assert!(!meta.needs_reimport());
    assert_eq!(
        s.models_using_source(&dir.0.join("art/trim finish.mtl"))?,
        vec!["trim"]
    );
    assert_eq!(s.model_file("trim")?, Some(imported.path.clone()));
    let redo = s.apply(imported.undo.unwrap())?;
    assert!(s.drain().contains(&Cost::Rig));
    assert_eq!(s.animations()?.model_sizes().next().unwrap().1, before);
    s.apply(redo)?;
    assert!(s.drain().contains(&Cost::Rig));
    s.save()?;
    assert_eq!(fs::read(&base)?, base_bytes);
    assert_eq!(fs::read(&path)?, original);
    assert!(dir
        .read("edit/entry.ron")
        .contains("imports/trim-rev1/model.lvm"));
    let loaded = read(&top)?;
    assert_eq!(
        loaded.animations()?.model_sizes().next().unwrap().1,
        grid.size
    );
    assert!(!loaded.model_source("trim")?.unwrap().needs_reimport());
    fs::write(&recipe, "broken recipe")?;
    assert!(loaded.model_source("trim")?.unwrap().needs_reimport());
    assert!(loaded.plan_model_reimport("trim")?.run().is_err());
    assert_eq!(loaded.model_file("trim")?, Some(imported.path));
    Ok(())
}

fn rows(path: &Path) -> Result<Scene> {
    use crate::kinds::{LayerDef, LayerIs, PlacementBy};
    let mut scene = read(path)?;
    let plan = scene.plan_model_import(Path::new("../art/trim.obj"), "rock", None)?;
    scene.commit_model_import(plan.run()?)?;
    scene.apply(Change::Define {
        name: "arches".into(),
        kind: "layer".into(),
        fields: Fields::of(&LayerDef {
            is: LayerIs::Placed {
                models: vec!["trim".into()],
                by: PlacementBy::Rule {
                    kind: "core:array".into(),
                    with: crate::file::raw_of(&crate::array::Array {
                        origin: [64, 256, 128],
                        count: [8, 3],
                        spacing: [32, 64],
                    })?,
                },
            },
        })?,
    })?;
    assert_eq!(scene.model_rule_layers("trim")?, vec!["arches"]);
    scene.save()?;
    scene.drain();
    Ok(scene)
}

#[test]
fn staged_rules_preserve_dirty_rows_and_edits_on_a_worker_and_through_undo() -> Result<()> {
    let dir = Scratch::new("stage-rules");
    let path = project(&dir);
    let mut scene = rows(&path)?;
    scene.apply(prop("hand", false)?)?;
    let id = scene.id("hand");
    let original = scene.voxels()?;
    let edit = [32_000_000, 120, -32_000_000];
    original.edit(|e| e.set(edit, 1));
    let key = scene.cache_key("near", 0.01);
    let count = |scene: &Scene| -> Result<usize> {
        let voxels = scene.voxels()?;
        Ok((0..16)
            .filter(|dx| voxels.voxel([64 + 7 * 32 + dx, 256, 128 + 2 * 64]) != 0)
            .count())
    };
    let before = count(&scene)?;
    assert!(before > 0);
    shape(&dir, "0.75");
    let plan = scene.plan_world_import(scene.plan_model_reimport("trim")?.run()?)?;
    let staged = std::thread::spawn(move || plan.run()).join().unwrap()?;
    let after = count(staged.scene())?;
    assert!(after > before, "{after} <= {before}");
    assert_eq!(count(&scene)?, before);
    assert_ne!(staged.scene().cache_key("near", 0.01), key);
    let (undo, model) = staged.install(&mut scene)?;
    let model = model.unwrap();
    assert!(model.path.is_file());
    assert_eq!(scene.id("hand"), id);
    assert_eq!(scene.voxels()?.voxel(edit), 1);
    assert!(scene.drain().contains(&Cost::World));
    assert!(!Arc::ptr_eq(&original, &scene.voxels()?));
    let redo = scene.plan_world_change(undo)?.run()?.install(&mut scene)?.0;
    assert_eq!(count(&scene)?, before);
    assert_eq!(scene.cache_key("near", 0.01), key);
    scene.plan_world_change(redo)?.run()?.install(&mut scene)?;
    assert_eq!(count(&scene)?, after);
    scene.save()?;
    let again = read(&path)?;
    assert_eq!(again.id("hand"), id);
    assert_eq!(again.voxels()?.voxel(edit), 1);
    assert_eq!(count(&again)?, after);
    Ok(())
}

#[test]
fn staged_world_never_overwrites_a_new_brush_stroke_or_new_row() -> Result<()> {
    let dir = Scratch::new("reject-stale");
    let mut scene = rows(&project(&dir))?;
    let old = scene.voxels()?;
    shape(&dir, "0.5");
    let plan = || scene.plan_world_import(scene.plan_model_reimport("trim")?.run()?);
    let staged = plan()?.run()?;
    let path = staged.scene().model_file("trim")?.unwrap();
    assert!(path.is_file());
    old.edit(|e| e.set([92, 303, 11], 2));
    assert!(staged.install(&mut scene).is_err());
    assert!(!path.exists());
    assert_eq!(scene.voxels()?.voxel([92, 303, 11]), 2);
    let staged = scene
        .plan_world_import(scene.plan_model_reimport("trim")?.run()?)?
        .run()?;
    scene.apply(prop("later", true)?)?;
    assert!(staged.install(&mut scene).is_err());
    assert!(scene.id("later").is_some());
    assert!(Arc::ptr_eq(&old, &scene.voxels()?));
    Ok(())
}

#[test]
fn equivalent_voxels_change_the_link_and_allow_an_inverse() -> Result<()> {
    let dir = Scratch::new("same-model-source");
    let mut scene = rows(&project(&dir))?;
    let key = scene.cache_key("near", 0.01);
    let recipe = dir.0.join("art/trim finish.mtl");
    fs::write(recipe, "newmtl clay\n# metadata only\n")?;
    let first = scene.model_file("trim")?.unwrap();
    let job = scene.plan_model_reimport("trim")?.run()?;
    let staged = scene.plan_world_import(job)?.run()?;
    let (inverse, _) = staged.install(&mut scene)?;
    assert_ne!(scene.model_file("trim")?.unwrap(), first);
    assert_eq!(scene.cache_key("near", 0.01), key);
    scene
        .plan_world_change(inverse)?
        .run()?
        .install(&mut scene)?;
    assert_eq!(scene.model_file("trim")?.unwrap(), first);
    Ok(())
}
