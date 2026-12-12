use super::super::{
    workflow::{enter, ex, keys, send, starter},
    Editor,
};
use super::*;
use anyhow::ensure;
use std::time::{Duration, Instant};
use voxel_scene::{kinds::Placed, Project};
use winit::keyboard::{KeyCode::*, ModifiersState as Mods};

fn finish(e: &mut Editor, scene: &Scene) -> Result<()> {
    let until = Instant::now() + Duration::from_secs(10);
    let panel = &mut e.studio.state.library;
    while panel.worker.is_some() || panel.index.saving.is_some() || panel.refresh_pending {
        panel.poll(scene, true);
        ensure!(Instant::now() < until, "Library timed out");
        std::thread::yield_now();
    }
    ensure!(panel.error.is_none(), "{:?}", panel.error);
    Ok(())
}

#[test]
fn find_unlinked_file_pin_locate_import_then_place_and_open_another_document() -> Result<()> {
    let (root, mut scene, mut editor, view, camera) = starter("core:flat")?;
    let project = Project::find(&root)?;
    let source = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?
        .scene("yard-import")
        .parent()
        .unwrap()
        .join("models/arch.vox");
    let folder = root.join("assets/Market Square/Arches");
    std::fs::create_dir_all(&folder)?;
    for i in 0..20 {
        std::fs::copy(&source, folder.join(format!("arch_{i:02}.vox")))?;
    }
    std::fs::create_dir_all(root.join("assets/.hidden"))?;
    std::fs::copy(&source, root.join("assets/.hidden/arch.vox"))?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(root.join("assets"), folder.join("loop"))?;
    project.create_scene(scene.registry(), "core:empty", "elsewhere")?;
    std::fs::create_dir_all(root.join("scenes/broken"))?;
    std::fs::write(project.scene("broken"), "malformed")?;
    let (e, s) = (&mut editor, &mut scene);
    send(e, s, KeyP, None, Mods::CONTROL | Mods::SHIFT)?;
    enter(e, s, r#"path:"market square" ext:vox is:unlinked"#)?;
    finish(e, s)?;
    e.paint_docks(s, &camera);
    let p = &e.studio.state.library;
    assert_eq!(p.result.len(), 20);
    assert!(p.index.warnings.iter().any(|e| e.contains("broken")));
    keys(e, s, &[PageDown, End, KeyK, Space])?;
    let p = &e.studio.state.library;
    assert_eq!(p.selected().unwrap().name, "arch_18.vox");
    assert_eq!(p.pins.len(), 1);
    assert!(!s.has_unsaved_changes());
    keys(e, s, &[KeyO])?;
    assert_eq!(
        e.studio.state.library.view.scope,
        Scope::Folder("assets/Market Square/Arches".into())
    );
    assert!(e.studio.state.library.query().is_empty());
    keys(e, s, &[BracketLeft])?;
    assert!(e.studio.state.library.query().contains("ext:vox"));
    assert_eq!(
        e.studio.state.library.selected().unwrap().name,
        "arch_18.vox"
    );
    // A fresh panel reads only the project cache, without the previous index.
    e.studio.state.library = Library::default();
    ex(e, s, "project")?;
    finish(e, s)?;
    keys(e, s, &[KeyH, KeyJ, Enter])?;
    let p = &e.studio.state.library;
    assert_eq!(p.view.scope, Scope::Pinned);
    assert_eq!(p.selected().unwrap().name, "arch_18.vox");
    keys(e, s, &[Enter])?;
    assert!(e.importing());
    keys(e, s, &[Enter])?;
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(result) = e.poll_import(s, None) {
            assert!(result?);
            break;
        }
        ensure!(Instant::now() < until, "Import timed out");
        std::thread::yield_now();
    }
    keys(e, s, &[Escape])?;
    ex(
        e,
        s,
        "project t:model is:definition is:unused uses:0 arch_18",
    )?;
    finish(e, s)?;
    assert_eq!(e.studio.state.library.result.len(), 1);
    keys(e, s, &[Enter])?;
    e.update_scale(1.);
    e.update_asset_preview(s, None, &camera, view)?;
    assert_eq!(e.asset_click(s, None, &camera, view)?, Some(true));
    let id = e.selected_id().context("Placement not selected")?;
    assert_eq!(s.typed::<Placed>(id).unwrap().model, "arch_18");
    ex(e, s, "project t:model is:used uses:>=1 arch_18")?;
    finish(e, s)?;
    assert_eq!(e.studio.state.library.result.len(), 1);
    ex(e, s, "project t:scene elsewhere")?;
    finish(e, s)?;
    keys(e, s, &[Enter])?;
    ensure!(
        e.studio.state.files.is_some(),
        "Dirty document lost the save prompt"
    );
    keys(e, s, &[Escape])?;
    ensure!(s.has_unsaved_changes());
    send(e, s, KeyS, None, Mods::CONTROL)?;
    let loaded = Scene::read(s.root_file(), s.registry(), &Default::default())?;
    assert_eq!(loaded.typed::<Placed>(id).unwrap().model, "arch_18");
    std::fs::remove_dir_all(root)?;
    Ok(())
}

/// A repeatable CPU exercise. Index the real stack and actual directory
/// entries, then time filtering by each prefix plus the inverse deletes.
#[test]
#[ignore = "creates 84,000 files and a scene with 20,000 extra definitions"]
fn large_project_search() -> Result<()> {
    use std::{fmt::Write, fs};
    let (root, scene, _, _, _) = starter("core:flat")?;
    let mut rows = String::from("\"model\": {\n");
    for i in 0..20_000 {
        writeln!(
            rows,
            r#""kits:pillar_{i:05}": (from: Made(by: "core:box", with: (size: (8, 48, 8), material: "linen"))),"#
        )?;
    }
    let file = scene.root_file();
    let data = fs::read_to_string(file)?.replacen("\"model\": {", &rows, 1);
    fs::write(file, data)?;
    let scene = Scene::read(file, scene.registry(), &Default::default())?;
    assert!(scene.defs("model").count() >= 20_000);
    let vox = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?
        .scene("yard-import")
        .parent()
        .unwrap()
        .join("models/arch.vox");
    const FOLDERS: usize = 420;
    for folder in 0..FOLDERS {
        // Keep the hard-link count per inode under filesystem limits.
        let copy = root.join(format!("arch_{}.vox", folder / 100));
        if folder % 100 == 0 {
            fs::copy(&vox, &copy)?;
        }
        let dir = root.join(format!("assets/sets/District {folder:02}/Props"));
        fs::create_dir_all(&dir)?;
        for i in 0..200 {
            let path = dir.join(format!("arch_{:05}.vox", folder * 200 + i));
            if fs::hard_link(&copy, &path).is_err() {
                fs::copy(&copy, path)?;
            }
        }
    }
    let start = Instant::now();
    let catalog = scene.import_catalog()?;
    let direct = start.elapsed();
    let start = Instant::now();
    let snapshot = scene.plan_asset_index();
    let setup = start.elapsed();
    let via_snapshot = snapshot.import_catalog()?;
    let complete = start.elapsed();
    eprintln!(
        "import catalog foreground {direct:?}, worker dispatch {setup:?}, total {complete:?}"
    );
    assert_eq!(catalog, via_snapshot);
    let mut panel = Library::default();
    let start = Instant::now();
    panel.start(&scene, true)?;
    let dispatch = start.elapsed();
    let index = panel
        .worker
        .take()
        .unwrap()
        .rx
        .recv_timeout(Duration::from_secs(30))??;
    let scan = start.elapsed();
    let install = Instant::now();
    panel.index = index;
    panel.populate(None);
    let install = install.elapsed();
    let count = panel.result.len();
    assert!(count >= 20_000 + FOLDERS * 200);
    let mut times = Vec::new();
    for _ in 0..5 {
        for (q, n) in [
            ("t:model kits:pillar_199", 100),
            ("path:district ext:vox arch_108", 100),
            ("is:unlinked path:sets -arch_00", FOLDERS * 200 - 1000),
        ] {
            for i in (1..=q.len()).chain((0..q.len()).rev()) {
                let now = Instant::now();
                panel.search(&q[..i]);
                times.push(now.elapsed());
                if i == q.len() {
                    assert_eq!(panel.result.len(), n, "{q}");
                }
            }
        }
    }
    times.sort();
    eprintln!("{} entries / dispatch {dispatch:?}, scan {scan:?}, populate {install:?}, {} queries median {:?}, p99 {:?}, max {:?}",
        count, times.len(), times[times.len()/2], times[times.len()*99/100], times.last().unwrap());
    let start = Instant::now();
    panel.mark_selection(Control::MarkAll);
    let mark = start.elapsed();
    let eligible = panel.importable_marks();
    assert!(eligible < count && eligible >= FOLDERS * 200);
    assert_eq!(panel.marks.len(), count);
    let start = Instant::now();
    panel.review_import(&scene)?;
    let review = start.elapsed();
    assert!(panel.review.take().unwrap().inputs.len() >= FOLDERS * 200);
    let start = Instant::now();
    panel.set_control(SetOp::Show)?;
    panel.save_name(NameOp::New, "All items")?;
    let save = start.elapsed();
    let start = Instant::now();
    panel.start(&scene, true)?;
    let mut foreground = Duration::ZERO;
    while panel.worker.is_some() || panel.index.saving.is_some() || panel.refresh_pending {
        let before = Instant::now();
        panel.poll(&scene, true);
        foreground = foreground.max(before.elapsed());
        ensure!(start.elapsed() < Duration::from_secs(30), "Refresh timeout");
        std::thread::yield_now();
    }
    assert_eq!(panel.marks.len(), count);
    let updated = start.elapsed();
    let start = Instant::now();
    panel.set_control(SetOp::Open)?;
    let reopen = start.elapsed();
    assert_eq!(panel.result.len(), count);
    eprintln!("mass select {mark:?}, review {review:?}, save {save:?}, reload total {updated:?} foreground {foreground:?}, reopen {reopen:?}");
    fs::remove_dir_all(root)?;
    Ok(())
}

fn batch_finished(e: &mut Editor, s: &mut Scene) -> Result<bool> {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(result) = e.poll_batch(s) {
            return result;
        }
        ensure!(Instant::now() < until, "Batch worker did not finish");
        std::thread::yield_now();
    }
}

#[test]
fn batch_marks_survive_search_and_refresh_then_cancel_group_undo_and_save() -> Result<()> {
    let (root, mut scene, mut editor, _, camera) = starter("core:flat")?;
    let (e, s) = (&mut editor, &mut scene);
    let repo = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let folder = root.join("assets/Studio");
    let arch = repo
        .scene("yard-import")
        .parent()
        .unwrap()
        .join("models/arch.vox");
    let audio = repo.scene("audio").parent().unwrap().join("chime.wav");
    std::fs::create_dir_all(folder.join("sounds"))?;
    for i in 0..22 {
        std::fs::copy(&arch, folder.join(format!("wall_{i:02}.vox")))?;
    }
    std::fs::copy(audio, folder.join("sounds/bell.wav"))?;
    let before = (s.defs("model").count(), s.defs("sound").count());
    ex(e, s, "project path:studio ext:vox")?;
    finish(e, s)?;
    e.paint_docks(s, &camera);
    keys(e, s, &[KeyV, KeyJ, KeyJ])?;
    send(e, s, KeyV, None, Mods::SHIFT)?;
    assert_eq!(e.studio.state.library.marks.len(), 3);
    keys(e, s, &[Escape])?;
    send(e, s, KeyA, None, Mods::CONTROL)?;
    assert_eq!(e.studio.state.library.marks.len(), 22);
    send(e, s, KeyP, None, Mods::CONTROL | Mods::SHIFT)?;
    enter(e, s, "ext:wav path:studio")?;
    keys(e, s, &[KeyV])?;
    std::fs::copy(&arch, folder.join("a_first.vox"))?;
    send(e, s, KeyR, None, Mods::SHIFT)?;
    finish(e, s)?;
    let panel = &e.studio.state.library;
    assert_eq!(panel.marks.len(), 23);
    assert_eq!(panel.importable_marks(), 23);
    assert!(panel
        .marks
        .iter()
        .all(|i| panel.index.rows[i].name != "a_first.vox"));
    keys(e, s, &[KeyI])?;
    e.paint_docks(s, &camera);
    keys(e, s, &[End, KeyX, KeyL, KeyH])?;
    assert_eq!(
        e.studio.state.library.review.as_ref().unwrap().inputs.len(),
        22
    );
    // Esc also wins the race against a worker which sent the result
    // but whose transaction hasn't yet reached the scene thread.
    keys(e, s, &[Enter, Escape])?;
    assert!(!batch_finished(e, s)?);
    assert_eq!(s.defs("model").count(), before.0);
    assert_eq!(s.defs("sound").count(), before.1);
    assert!(!s.has_unsaved_changes());
    keys(e, s, &[Enter])?;
    assert!(
        batch_finished(e, s)?,
        "{:?}",
        e.studio
            .state
            .library
            .review
            .as_ref()
            .and_then(|r| r.error.as_ref())
    );
    e.paint_docks(s, &camera);
    finish(e, s)?;
    let panel = &e.studio.state.library;
    assert_eq!(panel.view.scope, Scope::Imported);
    assert_eq!(panel.result.len(), 22);
    assert!(panel.marks.is_empty());
    assert_eq!(s.defs("model").count(), before.0 + 21);
    assert_eq!(s.defs("sound").count(), before.1 + 1);
    send(e, s, KeyZ, None, Mods::CONTROL)?;
    assert_eq!(s.defs("model").count(), before.0);
    assert_eq!(s.defs("sound").count(), before.1);
    e.paint_docks(s, &camera);
    finish(e, s)?;
    // Disk revisions remain for Redo. They must never be offered as
    // unlinked import inputs, including the cooked sound.wav file.
    let panel = &e.studio.state.library;
    assert_eq!(panel.result.len(), 0);
    assert!(!panel
        .index
        .rows
        .iter()
        .any(|row| row.path.contains("/imports/")));
    send(e, s, KeyY, None, Mods::CONTROL)?;
    send(e, s, KeyS, None, Mods::CONTROL)?;
    let reloaded = Scene::read(s.root_file(), s.registry(), &Default::default())?;
    assert_eq!(reloaded.defs("model").count(), before.0 + 21);
    assert!(reloaded.stage().definition("sound", "bell").is_some());
    std::fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn saved_sets_are_stable_queries_are_live_and_neither_modifies_the_scene() -> Result<()> {
    let (root, mut scene, mut editor, _, cam) = starter("core:empty")?;
    let (e, s) = (&mut editor, &mut scene);
    let dir = root.join("assets/Library/Props");
    std::fs::create_dir_all(&dir)?;
    for name in ["North.vox", "South.vox", "East.vox"] {
        std::fs::write(dir.join(name), [0; 8])?;
    }
    let project = "project path:Library ext:vox";
    ex(e, s, project)?;
    finish(e, s)?;
    e.paint_docks(s, &cam);
    keys(e, s, &[KeyV, KeyJ, KeyV, KeyB, KeyN])?;
    enter(e, s, "Winter kit")?;
    keys(e, s, &[KeyS])?;
    enter(e, s, "All props")?;
    keys(e, s, &[Escape, Escape])?;
    assert_eq!(e.studio.state.library.index.saved.len(), 2);
    assert!(e.studio.state.library.marks.is_empty());
    assert!(!s.has_unsaved_changes());
    // One member has gone missing. A structurally distinct new prop should
    // show up only in the saved search when we restart.
    std::fs::rename(dir.join("East.vox"), dir.join("West.vox"))?;
    e.studio.state.library = Library::default();
    ex(e, s, "collections winter")?;
    finish(e, s)?;
    e.paint_docks(s, &cam);
    keys(e, s, &[Enter])?;
    let p = &e.studio.state.library;
    assert_eq!(p.view.scope, Scope::Collection("Winter kit".into()));
    assert_eq!(p.result.len(), 1);
    assert_eq!(p.selected().unwrap().name, "North.vox");
    ex(e, s, "collections props")?;
    keys(e, s, &[Enter])?;
    let p = &e.studio.state.library;
    assert_eq!(p.result.len(), 3);
    assert_eq!(p.query(), "path:Library ext:vox");
    keys(e, s, &[End, KeyV, KeyB, End, KeyA, KeyR])?;
    send(e, s, KeyA, None, Mods::CONTROL)?;
    enter(e, s, "Winter set")?;
    e.paint_docks(s, &cam);
    keys(e, s, &[Enter])?;
    let p = &e.studio.state.library;
    assert_eq!(p.view.scope, Scope::Collection("Winter set".into()));
    assert_eq!(p.result.len(), 2);
    keys(e, s, &[KeyB, KeyX, Enter])?;
    assert_eq!(e.studio.state.library.result.len(), 1);
    keys(e, s, &[KeyB, Delete, Escape])?;
    assert_eq!(e.studio.state.library.index.saved.len(), 2);
    keys(e, s, &[KeyG, KeyG, KeyI, Space])?;
    assert_eq!(e.studio.state.library.chooser.as_ref().unwrap().selected, 0);
    send(e, s, KeyG, None, Mods::SHIFT)?;
    assert_eq!(e.studio.state.library.chooser.as_ref().unwrap().selected, 1);
    keys(e, s, &[Delete, Enter])?;
    assert_eq!(e.studio.state.library.index.saved.len(), 1);
    ex(e, s, "project")?;
    assert!(!e.studio.state.library.choosing());
    // Deleting the collection leaves the source files alone.
    assert!(dir.join("North.vox").is_file());
    e.studio.state.library = Library::default();
    ex(e, s, "collections")?;
    finish(e, s)?;
    assert_eq!(e.studio.state.library.index.saved.len(), 1);
    assert!(!s.has_unsaved_changes());
    std::fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn new_marks_during_scan_follow_same_named_files_and_rapid_changes_reach_disk() -> Result<()> {
    let (root, mut scene, mut editor, _, _) = starter("core:empty")?;
    let (e, s) = (&mut editor, &mut scene);
    for folder in ["port", "starboard", "lower"] {
        let path = root.join("assets").join(folder);
        std::fs::create_dir_all(&path)?;
        std::fs::write(path.join("Ångström.vox"), [0; 8])?;
    }
    ex(e, s, "project Ångström is:duplicate")?;
    finish(e, s)?;
    let p = &mut e.studio.state.library;
    assert_eq!(p.result.len(), 3);
    // Cross the cursor with another identically named file while reindexing.
    std::fs::create_dir_all(root.join("assets/above"))?;
    std::fs::write(root.join("assets/above/ångström.vox"), [0; 4])?;
    p.start(s, true)?;
    p.mark_selection(Control::Toggle(1));
    let id = p.selected().unwrap().id();
    finish(e, s)?;
    let p = &mut e.studio.state.library;
    assert_eq!(p.result.len(), 4);
    assert_eq!(p.selected().unwrap().id(), id);
    assert_eq!(
        p.marks.iter().collect::<Vec<_>>(),
        [p.index.find(&id).unwrap()]
    );
    p.set_control(SetOp::Show)?;
    p.save_name(NameOp::New, "One")?;
    p.save_name(NameOp::Save, "All")?;
    assert!(p.save_name(NameOp::Save, "one").is_err());
    p.save_name(NameOp::Rename, "Live")?;
    // Switching documents drains the newest queued revision.
    *p = Library::default();
    ex(e, s, "collections one")?;
    finish(e, s)?;
    let p = &mut e.studio.state.library;
    assert_eq!(p.index.saved.len(), 2);
    assert!(p.index.saved.contains_key("Live"));
    p.set_control(SetOp::Open)?;
    assert_eq!(p.result.len(), 1);
    assert_eq!(p.selected().unwrap().id(), id);
    std::fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn write_failure_restores_the_last_durable_collection_and_unreadable_data_is_preserved(
) -> Result<()> {
    let (root, mut scene, mut editor, _, _) = starter("core:empty")?;
    let (e, s) = (&mut editor, &mut scene);
    ex(e, s, "project t:scene")?;
    finish(e, s)?;
    let p = &mut e.studio.state.library;
    p.set_control(SetOp::Show)?;
    p.save_name(NameOp::New, "Baseline")?;
    finish(e, s)?;
    let p = &mut e.studio.state.library;
    let path = p.index.set_path()?;
    // Block the temporary file independently of the user's permissions.
    let tmp = path.with_extension(format!("ron.{}.tmp", std::process::id()));
    std::fs::create_dir(&tmp)?;
    p.save_name(NameOp::Rename, "Broken")?;
    p.set_control(SetOp::Open)?;
    assert!(finish(e, s).is_err());
    let p = &mut e.studio.state.library;
    assert!(p.index.saved.contains_key("Baseline"));
    assert!(!p.index.saved.contains_key("Broken"));
    assert_eq!(p.view.scope, Scope::All);
    std::fs::remove_dir(tmp)?;
    std::fs::write(&path, "unreadable")?;
    *p = Library::default();
    ex(e, s, "project t:scene")?;
    finish(e, s)?;
    let p = &mut e.studio.state.library;
    p.set_control(SetOp::Show)?;
    assert!(p.save_name(NameOp::New, "Blocked").is_err());
    assert_eq!(std::fs::read_to_string(&path)?, "unreadable");
    std::fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn sorting_preserves_cursor_search_metadata_and_folder_boundaries() -> Result<()> {
    use std::fs;
    let (root, mut scene, mut editor, _, cam) = starter("core:empty")?;
    let (e, s) = (&mut editor, &mut scene);
    for (name, size) in [
        ("A/a.vox", 1024),
        ("A/a old/z.vox", 4096),
        ("A/a old/p.vox", 1024),
        ("A2/k.vox", 1023),
        ("A/other.glb", 4096),
    ] {
        let path = root.join("assets").join(name);
        fs::create_dir_all(path.parent().unwrap())?;
        let file = fs::File::create(path)?;
        file.set_len(size)?;
        let age = if name.ends_with("z.vox") { 12 } else { 169 };
        file.set_modified(std::time::SystemTime::now() - Duration::from_secs(3600 * age))?;
    }
    ex(e, s, "project ext:vox")?;
    finish(e, s)?;
    e.paint_docks(s, &cam);
    keys(e, s, &[KeyO])?;
    assert_eq!(
        e.studio.state.library.view.scope,
        Scope::Folder("assets/A".into())
    );
    assert_eq!(e.studio.state.library.result.len(), 4);
    keys(e, s, &[Slash])?;
    enter(e, s, "ext:vox size:>=1KiB")?;
    assert_eq!(e.studio.state.library.result.len(), 3);
    send(e, s, KeyS, None, Mods::SHIFT)?;
    e.paint_docks(s, &cam);
    keys(e, s, &[End, KeyH, KeyH, Enter])?;
    let p = &e.studio.state.library;
    assert_eq!(p.view.order, Order::Size);
    assert_eq!(p.selected().unwrap().name, "a.vox");
    assert_eq!(p.index.rows[p.result[0]].name, "z.vox");
    keys(e, s, &[Home, KeyB, KeyS])?;
    enter(e, s, "Large props")?;
    keys(e, s, &[Escape])?;
    ex(e, s, "sort folder")?;
    let p = &e.studio.state.library;
    assert_eq!(p.selected().unwrap().name, "z.vox");
    ex(e, s, "project is:source age:<1d size:>1.5KiB -ext:glb")?;
    assert_eq!(e.studio.state.library.result.len(), 1);
    assert_eq!(e.studio.state.library.selected().unwrap().name, "z.vox");
    e.studio.state.library = Library::default();
    ex(e, s, "collections props")?;
    finish(e, s)?;
    keys(e, s, &[Enter])?;
    let p = &e.studio.state.library;
    assert_eq!(p.view.order, Order::Size);
    assert_eq!(p.result.len(), 3);
    assert_eq!(p.selected().unwrap().name, "z.vox");
    assert_eq!(p.view.scope, Scope::Folder("assets/A".into()));
    assert!(!s.has_unsaved_changes());
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn wide_panel_and_its_cursor_return_after_play() -> Result<()> {
    let (root, mut scene, mut editor, _, cam) = starter("core:empty")?;
    let (e, s) = (&mut editor, &mut scene);
    ex(e, s, "project is:definition")?;
    finish(e, s)?;
    keys(e, s, &[End])?;
    let selected = e.studio.state.library.selected().unwrap().id();
    let extent = ash::vk::Extent2D {
        width: 1760,
        height: 1050,
    };
    let compact = e.studio.state.layout.assets;
    send(e, s, KeyW, None, Mods::CONTROL)?;
    keys(e, s, &[KeyO])?;
    e.layout_docks(extent, 1.);
    e.paint_docks(s, &cam);
    let wide = e.studio.state.layout.assets;
    assert_eq!(wide.w, 1760);
    assert!(wide.h > compact.h);
    e.set_playing(Some(false));
    e.layout_docks(extent, 1.);
    e.paint_docks(s, &cam);
    assert_eq!(e.studio.state.layout.assets, compact);
    e.set_playing(None);
    e.layout_docks(extent, 1.);
    e.paint_docks(s, &cam);
    assert_eq!(e.studio.state.layout.assets, wide);
    assert!(e.studio.state.library_open());
    assert_eq!(e.studio.state.library.selected().unwrap().id(), selected);
    ex(e, s, "wide")?;
    e.layout_docks(extent, 1.);
    assert_eq!(e.studio.state.layout.assets, compact);
    std::fs::remove_dir_all(root)?;
    Ok(())
}
