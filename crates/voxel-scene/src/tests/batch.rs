use super::*;
use crate::import::MediaKind;
use std::fs;

fn inputs(dir: &Scratch) -> Result<Vec<PathBuf>> {
    let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let scenes = &project.scenes_dir;
    for folder in ["a", "b"] {
        fs::create_dir_all(dir.0.join(folder))?;
        fs::copy(
            scenes.join("yard-import/models/arch.vox"),
            dir.0.join(folder).join("arch.vox"),
        )?;
    }
    Ok(vec![
        "a/arch.vox".into(),
        scenes.join("courier/courier.glb"),
        "b/arch.vox".into(),
        scenes.join("audio/chime.wav"),
        scenes.join("yard-mesh/models/buttress.obj"),
    ])
}

#[test]
fn mixed_import_is_one_definition_edit_and_survives_undo_redo_save() -> Result<()> {
    let dir = Scratch::new("batch_mixed");
    let mut scene = yard_in(&dir);
    let old = scene.stage.clone();
    let plan = scene.plan_import_batch(inputs(&dir)?, "stone")?;
    let batch = scene.commit_import_batch(plan.run()?)?;
    let names: Vec<_> = batch.assets.iter().map(|item| item.name.as_str()).collect();
    assert_eq!(names, ["arch", "courier", "arch-2", "chime", "buttress"]);
    for item in &batch.assets {
        assert!(scene.stage.definition(&item.kind, &item.name).is_some());
    }
    assert!(scene.media_file(MediaKind::Mesh, "courier")?.is_file());
    assert!(scene.media_file(MediaKind::Sound, "chime")?.is_file());
    let new = scene.stage.clone();
    let redo = scene.apply(batch.undo)?;
    assert_eq!(old, scene.stage);
    assert!(!scene.has_unsaved_changes());
    scene.apply(redo)?;
    assert_eq!(new, scene.stage);
    scene.save()?;
    let reopened = Scene::read(scene.root_file(), scene.registry(), &Default::default())?;
    assert_eq!(new, reopened.stage);
    assert!(reopened.model_file("arch-2")?.unwrap().is_file());
    Ok(())
}

#[test]
fn cancellation_bad_inputs_late_collisions_and_missing_outputs_clean_only_owned_files() -> Result<()>
{
    let dir = Scratch::new("batch_rollback");
    let mut scene = yard_in(&dir);
    let paths = inputs(&dir)?;
    let keep = dir.file("imports/unrelated/original.txt", "keep");
    let verify = |s: &Scene| -> Result<()> {
        assert_eq!(fs::read_to_string(&keep)?, "keep");
        assert_eq!(fs::read_dir(dir.0.join("imports"))?.count(), 1);
        assert!(s.stage.definition("model", "arch").is_none());
        assert!(s.stage.definition("mesh", "courier").is_none());
        Ok(())
    };
    let plan = scene.plan_import_batch(paths.clone(), "stone")?;
    assert!(plan.run_while(|done, _| done < 3).is_err());
    verify(&scene)?;
    for bad in [
        dir.file("broken.wav", "broken"),
        PathBuf::from("missing.obj"),
        paths[0].clone(),
    ] {
        let mut attempt = paths.clone();
        attempt[3] = bad;
        assert!(scene.plan_import_batch(attempt, "stone")?.run().is_err());
        verify(&scene)?;
    }
    let prepared = scene.plan_import_batch(paths.clone(), "stone")?.run()?;
    fs::remove_file(dir.0.join("imports/chime/sound.wav"))?;
    assert!(scene.commit_import_batch(prepared).is_err());
    verify(&scene)?;
    assert!(!scene.has_unsaved_changes());
    let prepared = scene.plan_import_batch(paths, "stone")?.run()?;
    scene.apply(Change::Define {
        kind: "model".into(),
        name: "arch-2".into(),
        fields: scene
            .stage
            .definition("model", "yard:post")
            .unwrap()
            .clone(),
    })?;
    let occupied = scene.stage.clone();
    assert!(scene.commit_import_batch(prepared).is_err());
    verify(&scene)?;
    assert_eq!(scene.stage, occupied);
    Ok(())
}

/// A common production case is many kits with the same basename.
/// The timings include conversion, durable writes and one grouped undo.
#[test]
#[ignore = "writes 1,000 revisions in a temporary project"]
fn named_collisions_in_a_large_import() -> Result<()> {
    use std::time::Instant;
    let dir = Scratch::new("large_import");
    let mut scene = yard_in(&dir);
    let original = scene.stage.clone();
    let first = dir.0.join("a/arch.vox");
    inputs(&dir)?;
    let mut paths = Vec::new();
    for n in 0..1000 {
        let folder = dir.0.join(n.to_string());
        fs::create_dir(&folder)?;
        let file = folder.join("arch.vox");
        fs::copy(&first, &file)?;
        paths.push(file);
    }
    let now = Instant::now();
    let batch = scene.plan_import_batch(paths, "stone")?;
    let plan = now.elapsed();
    let now = Instant::now();
    let job = batch.run()?;
    let convert = now.elapsed();
    let now = Instant::now();
    let result = scene.commit_import_batch(job)?;
    let commit = now.elapsed();
    assert_eq!(result.assets[999].name, "arch-1000");
    assert!(scene.stage.definition("model", "arch-1000").is_some());
    let now = Instant::now();
    let redo = scene.apply(result.undo)?;
    let undo = now.elapsed();
    assert_eq!(scene.stage, original);
    let now = Instant::now();
    scene.apply(redo)?;
    let redo = now.elapsed();
    assert!(scene.stage.definition("model", "arch-1000").is_some());
    eprintln!("1,000 same-stem inputs, plan {plan:?}, convert {convert:?}, commit {commit:?}, undo {undo:?}, redo {redo:?}");
    Ok(())
}
