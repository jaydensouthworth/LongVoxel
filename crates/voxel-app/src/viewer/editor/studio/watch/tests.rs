use super::*;
use std::{fs, path::Path};
use voxel_scene::{package::PackageOptions, Overrides, Project, Registry};
use winit::keyboard::{KeyCode, ModifiersState as Mods};

/// Finish one scanner round and any conversion it starts, without waiting
/// for the editor's wall clock interval.
fn round(e: &mut Editor, s: &mut Scene) -> Result<Option<bool>> {
    let deadline = Instant::now() + Duration::from_secs(5);
    e.studio.state.watch.check_now();
    loop {
        if let Some(result) = e.poll_sources(s, None) {
            return result.map(Some);
        }
        let w = &e.studio.state.watch;
        if !w.waiting && w.refresh.is_none() {
            return Ok(None);
        }
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
}

#[test]
fn active_sources_follow_stable_saves_and_leave_edit_history_in_charge() -> Result<()> {
    let root =
        std::env::temp_dir().join(format!("lv-source-editor-{}", voxel_scene::IdText::mint()));
    let reg = Registry::core();
    let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    project.package(
        &root,
        &reg,
        &PackageOptions {
            scenes: ["yard-mesh".into()].into(),
            sources: true,
            ..Default::default()
        },
    )?;
    let file = Project::find(&root)?.scene("yard-mesh");
    let mut scene = Scene::read(&file, &reg, &Overrides::default())?;
    let model = "yard:buttress";
    let mut ed = Editor::default();
    ed.toggle(true);
    ed.mount(&scene, None)?;
    ed.ex(&mut scene, None, "watch")?;
    round(&mut ed, &mut scene)?;
    let watch = &mut ed.studio.state.watch;
    let i = watch
        .rows
        .iter()
        .position(|r| r.check.file.name == model)
        .unwrap();
    assert!(!watch.rows[i].check.tracked());
    watch.start(&scene, i, false)?;
    assert_eq!(round(&mut ed, &mut scene)?, Some(true));
    round(&mut ed, &mut scene)?;
    let original = scene.model_file(model)?.unwrap();
    let source = scene.model_source(model)?.unwrap();
    let input = |ext: &str| {
        source
            .inputs
            .iter()
            .map(|f| &f.path)
            .find(|p| p.extension().unwrap() == ext)
            .unwrap()
    };
    let obj = input("obj");
    let mtl = input("mtl");
    assert!(obj.starts_with(&root) && mtl.starts_with(&root));
    let text = fs::read_to_string(obj)?;
    let library = fs::read_to_string(mtl)?;
    fs::write(mtl, library.replace("0.30", "0.34"))?;
    for _ in 0..2 {
        assert_eq!(round(&mut ed, &mut scene)?, None);
    }
    assert!(ed.studio.state.watch.changed("model", model));
    ed.ex(&mut scene, None, "watch auto")?;
    // Enabling is not permission to replace a revision that was already stale.
    for _ in 0..2 {
        assert_eq!(round(&mut ed, &mut scene)?, None);
    }
    assert_eq!(ed.history_depth(), (1, 0));
    let focus = ed.studio.state.focus;
    fs::write(obj, "bad")?;
    assert_eq!(round(&mut ed, &mut scene)?, None);
    fs::write(obj, text.replace("1.5", "2.5"))?;
    assert_eq!(round(&mut ed, &mut scene)?, None);
    assert_eq!(round(&mut ed, &mut scene)?, Some(true));
    let next = scene.model_file(model)?.unwrap();
    assert_ne!(next, original);
    assert_eq!(focus, ed.studio.state.focus);
    assert_eq!(ed.history_depth(), (2, 0));
    assert!(ed.key(&mut scene, KeyCode::KeyZ, Mods::CONTROL)?);
    for _ in 0..3 {
        assert_eq!(round(&mut ed, &mut scene)?, None);
    }
    assert_eq!(scene.model_file(model)?.unwrap(), original);
    assert_eq!(ed.history_depth(), (1, 1));
    assert!(ed.key(&mut scene, KeyCode::KeyY, Mods::CONTROL)?);
    round(&mut ed, &mut scene)?;
    fs::remove_file(mtl)?;
    for _ in 0..2 {
        assert_eq!(round(&mut ed, &mut scene)?, None);
    }
    assert!(ed.studio.state.watch.rows[i].check.missing());
    fs::write(mtl, library)?;
    fs::write(obj, "broken")?;
    assert_eq!(round(&mut ed, &mut scene)?, None);
    assert!(round(&mut ed, &mut scene).is_err());
    assert!(ed.studio.state.watch.rows[i].failure.is_some());
    for _ in 0..2 {
        assert_eq!(round(&mut ed, &mut scene)?, None);
    }
    assert_eq!(scene.model_file(model)?.unwrap(), next);
    fs::write(obj, text)?;
    round(&mut ed, &mut scene)?;
    assert_eq!(round(&mut ed, &mut scene)?, Some(true));
    assert_eq!(ed.history_depth(), (3, 0));
    ed.ex(&mut scene, None, "watch off")?;
    assert!(ed.studio.state.watch.worker.is_none());
    scene.save()?;
    let reopened = Scene::read(&file, &reg, &Overrides::default())?;
    assert_eq!(reopened.model_source(model)?.unwrap(), source);
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn a_check_which_races_an_unsaved_batch_or_undo_cannot_replace_the_current_list() -> Result<()> {
    let (root, mut s, mut e, _, _) = super::super::workflow::starter("core:flat")?;
    let src = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?
        .scene("audio")
        .parent()
        .unwrap()
        .join("chime.wav");
    let input = root.join("chime.wav");
    fs::copy(src, &input)?;
    let pending = s.plan_import_batch(vec![input], "stone")?.run()?;
    let w = &mut e.studio.state.watch;
    w.scan(&s, true)?;
    assert!(w.waiting);
    let added = s.commit_import_batch(pending)?;
    assert_eq!(round(&mut e, &mut s)?, None);
    let w = &mut e.studio.state.watch;
    assert!(w
        .rows
        .iter()
        .any(|r| r.check.file.name == "chime" && r.check.tracked()));
    w.check_now();
    w.scan(&s, true)?;
    assert!(w.waiting);
    s.apply(added.undo)?;
    assert_eq!(round(&mut e, &mut s)?, None);
    let w = &mut e.studio.state.watch;
    assert!(!w.rows.iter().any(|r| r.check.file.name == "chime"));
    fs::remove_dir_all(root)?;
    Ok(())
}
