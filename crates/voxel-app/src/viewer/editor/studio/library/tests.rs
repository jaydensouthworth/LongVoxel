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
    while panel.worker.is_some() {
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
    ex(e, s, "project t:model is:definition arch_18")?;
    finish(e, s)?;
    assert_eq!(e.studio.state.library.result.len(), 1);
    keys(e, s, &[Enter])?;
    e.update_scale(1.);
    e.update_asset_preview(s, None, &camera, view)?;
    assert_eq!(e.asset_click(s, None, &camera, view)?, Some(true));
    let id = e.selected_id().context("Placement not selected")?;
    assert_eq!(s.typed::<Placed>(id).unwrap().model, "arch_18");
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
    fs::remove_dir_all(root)?;
    Ok(())
}
