//! Replay the keyboard and surface path of a docked editing session. No
//! desktop, dialog automation or driver required for the ordinary suite.
use super::*;
use anyhow::{ensure, Context};
use std::{
    path::Path,
    time::{Duration, Instant},
};
use voxel_engine::types::Camera;
use voxel_scene::{
    kinds::{Placed, Transform},
    package::PackageOptions,
    Overrides, Project, Registry,
};
use winit::keyboard::{KeyCode::*, ModifiersState as Mods};

pub(super) fn send(
    e: &mut Editor,
    s: &mut Scene,
    code: KeyCode,
    text: Option<&str>,
    mods: Mods,
) -> Result<()> {
    if let Some(result) = e.import_key(s, code, text, mods) {
        result?;
        return Ok(());
    }
    if e.dock_key(s, None, code, text, mods, false)?.is_none() {
        e.key(s, code, mods)?;
    }
    Ok(())
}

pub(super) fn keys(e: &mut Editor, s: &mut Scene, codes: &[KeyCode]) -> Result<()> {
    for &key in codes {
        send(e, s, key, None, Mods::empty())?;
    }
    Ok(())
}

pub(super) fn enter(e: &mut Editor, s: &mut Scene, text: &str) -> Result<()> {
    send(e, s, KeyX, Some(text), Mods::empty())?;
    keys(e, s, &[Enter])
}

pub(super) fn ex(e: &mut Editor, s: &mut Scene, cmd: &str) -> Result<()> {
    send(e, s, Semicolon, Some(":"), Mods::SHIFT)?;
    enter(e, s, cmd)
}

#[test]
fn import_filter_place_inspect_reparent_undo_save_reopen_and_play() -> Result<()> {
    let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let dir = std::env::temp_dir().join(format!("lv-dock-{}", voxel_scene::IdText::mint()));
    let reg = Registry::core();
    project.package(
        &dir,
        &reg,
        &PackageOptions {
            scenes: ["yard".into(), "yard-mesh".into()].into(),
            sources: true,
            ..Default::default()
        },
    )?;
    let file = Project::find(&dir)?.scene("yard");
    let open = || Scene::read(&file, &reg, &Overrides::default());
    let mut s = open()?;
    let mut e = Editor::default();
    e.toggle(true);
    e.mount(&s, None)?;
    let extent = vk::Extent2D {
        width: 1760,
        height: 1050,
    };
    e.layout_docks(extent, 1.);
    e.update_scale(1.);
    let view = e.viewport(1760, 1050, extent);
    let start = s.start();
    let cam = Camera {
        pos: start.at.into(),
        yaw: start.yaw_deg.to_radians(),
        pitch: start.pitch_deg.to_radians(),
        fov_y: start.fov_deg.to_radians(),
    };
    keys(&mut e, &mut s, &[KeyI])?;
    assert!(e.importing());
    let source = project
        .scene("yard-mesh")
        .parent()
        .unwrap()
        .join("models/buttress.obj");
    enter(&mut e, &mut s, source.to_str().unwrap())?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(result) = e.poll_import(&mut s, None) {
            assert!(result?);
            break;
        }
        ensure!(Instant::now() < deadline, "model import timed out");
        std::thread::sleep(Duration::from_millis(2));
    }
    // Assets is already focused after import. A second A must never open a
    // hidden, unfiltered picker and place the first object from that list.
    keys(&mut e, &mut s, &[Escape, KeyA, Slash])?;
    enter(&mut e, &mut s, "butt")?;
    assert_eq!(e.studio.state.gallery.get().unwrap().1, "buttress");
    keys(&mut e, &mut s, &[Enter])?;
    e.cursor = Some([795., 597.]);
    e.update_scale(1.);
    assert_eq!(e.asset_click(&mut s, None, &cam, view)?, Some(true));
    let id = e.selected_id().context("placement not selected")?;
    assert_eq!(s.typed::<Placed>(id).unwrap().model, "buttress");
    keys(&mut e, &mut s, &[KeyC, KeyI])?;
    enter(&mut e, &mut s, "Lodge")?;
    keys(&mut e, &mut s, &[KeyJ, KeyJ, KeyI])?;
    enter(&mut e, &mut s, "510.125")?;
    keys(&mut e, &mut s, &[KeyJ, KeyJ, KeyJ, KeyI])?;
    enter(&mut e, &mut s, "23.5")?;
    ex(&mut e, &mut s, "add Light")?;
    let row = s.row_of(id).unwrap();
    let world = s.stage().placed(row);
    assert_eq!(world.at[0], 510.125);
    assert_eq!(s.typed::<Transform>(id).unwrap().rot.yaw_pitch().0, 23.5);
    ex(&mut e, &mut s, "parent post")?;
    assert_eq!(s.stage().placed(s.row_of(id).unwrap()).at, world.at);
    send(&mut e, &mut s, KeyZ, None, Mods::CONTROL)?;
    assert!(s.stage().entities()[s.row_of(id).unwrap()].parent.is_none());
    send(&mut e, &mut s, KeyY, None, Mods::CONTROL)?;
    send(&mut e, &mut s, KeyS, None, Mods::CONTROL)?;
    let mut reopened = open()?;
    let r = &reopened.stage().entities()[reopened.row_of(id).context("missing saved model")?];
    assert_eq!(r.name, "Lodge");
    assert_eq!(r.parent.as_ref().unwrap().0, "post");
    assert!(r.parts.get("Light").is_some());
    assert_eq!(reopened.typed::<Placed>(id).unwrap().model, "buttress");
    assert_eq!(
        reopened.stage().placed(reopened.row_of(id).unwrap()).at,
        world.at
    );
    reopened.play_external(|_| Ok(()))?;
    reopened.despawn(id)?;
    assert!(!reopened.stage().in_use(reopened.row_of(id).unwrap()));
    reopened.stop()?;
    assert!(reopened.stage().in_use(reopened.row_of(id).unwrap()));
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn linked_asset_preview_matches_placed_members_and_history() -> Result<()> {
    let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let mut s = Scene::read(
        &project.scene("waystation"),
        &Registry::core(),
        &Overrides::default(),
    )?;
    let mut e = Editor::default();
    e.toggle(true);
    e.mount(&s, None)?;
    let extent = vk::Extent2D {
        width: 1760,
        height: 1050,
    };
    e.layout_docks(extent, 1.);
    let view = e.viewport(1760, 1050, extent);
    let cam = Camera {
        pos: [15., 14., 20.].into(),
        yaw: 0.,
        pitch: -1.3,
        fov_y: 60f32.to_radians(),
    };
    ex(&mut e, &mut s, "find second")?;
    let before = e.selected_id().unwrap();
    keys(&mut e, &mut s, &[KeyA, Slash])?;
    enter(&mut e, &mut s, "blue-gate")?;
    keys(&mut e, &mut s, &[Enter])?;
    e.cursor = Some([795., 597.]);
    e.update_scale(1.);
    e.update_asset_preview(&s, None, &cam, view)?;
    let ghost = e.palette.as_ref().unwrap().bounds().unwrap();
    assert_eq!(ghost.lo[1], 8.);
    assert_eq!(e.asset_click(&mut s, None, &cam, view)?, Some(true));
    let root = e.selected_id().unwrap();
    assert_ne!(root, before);
    let key = s.id_text(root).unwrap().0.clone();
    let mut bounds: Option<voxel_scene::Bounds> = None;
    let mut placed = 0;
    for (row, _) in s.stage().entities().iter().enumerate() {
        if s.stage()
            .template_member(row)
            .is_some_and(|m| m.instance.0 == key)
        {
            if let Some(b) = s.placed_bounds(s.stage().id(row))? {
                placed += 1;
                bounds = Some(bounds.map_or(b, |old| old.with(b)));
            }
        }
    }
    assert!(placed >= 9);
    assert_eq!(Some(ghost), bounds);
    let light = s.id(&format!("{key}/lamp/light")).unwrap();
    send(&mut e, &mut s, KeyZ, None, Mods::CONTROL)?;
    assert_eq!(e.selected_id(), Some(before));
    assert!(s.row_of(light).is_none());
    send(&mut e, &mut s, KeyY, None, Mods::CONTROL)?;
    assert_eq!(e.selected_id(), Some(root));
    assert!(s.row_of(light).is_some());
    Ok(())
}

#[test]
fn command_history_contextual_completion_and_nested_creation() -> Result<()> {
    let p = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let mut s = Scene::read(
        &p.scene("waystation"),
        &Registry::core(),
        &Overrides::default(),
    )?;
    let mut e = Editor::default();
    e.toggle(true);
    e.mount(&s, None)?;
    e.layout_docks(
        vk::Extent2D {
            width: 1760,
            height: 1050,
        },
        1.,
    );
    let start = s.start();
    let start_at = start.at;
    e.studio.state.camera = Some(Camera {
        pos: start.at.into(),
        yaw: 0.,
        pitch: 0.,
        fov_y: start.fov_deg.to_radians(),
    });
    send(&mut e, &mut s, Digit3, None, Mods::CONTROL)?;
    assert_eq!(e.studio.state.focus, Focus::Inspector);
    keys(&mut e, &mut s, &[KeyN])?;
    enter(&mut e, &mut s, "empty Plaza")?;
    let root = e.selected_id().context("missing new root")?;
    assert_eq!(s.stage().entities()[s.row_of(root).unwrap()].name, "Plaza");
    send(&mut e, &mut s, KeyP, None, Mods::CONTROL)?;
    send(&mut e, &mut s, KeyA, Some("add Li"), Mods::empty())?;
    keys(&mut e, &mut s, &[Tab])?;
    assert_eq!(
        e.studio.state.input.as_ref().unwrap().line.text,
        "add Light"
    );
    keys(&mut e, &mut s, &[Enter])?;
    assert!(s.typed::<voxel_scene::effects::Light>(root).is_some());
    // History restores the draft when returning past the newest item.
    send(&mut e, &mut s, Semicolon, Some(":"), Mods::SHIFT)?;
    send(&mut e, &mut s, KeyA, Some("parent "), Mods::empty())?;
    keys(&mut e, &mut s, &[ArrowUp])?;
    assert_eq!(
        e.studio.state.input.as_ref().unwrap().line.text,
        "add Light"
    );
    keys(&mut e, &mut s, &[ArrowDown])?;
    assert_eq!(e.studio.state.input.as_ref().unwrap().line.text, "parent ");
    keys(&mut e, &mut s, &[Escape])?;
    ex(&mut e, &mut s, "remove Light")?;
    assert!(s.typed::<voxel_scene::effects::Light>(root).is_none());
    send(&mut e, &mut s, KeyN, None, Mods::SHIFT)?;
    enter(&mut e, &mut s, "camera Lookout")?;
    let cam = e.selected_id().unwrap();
    assert_eq!(
        s.stage().entities()[s.row_of(cam).unwrap()].parent.as_ref(),
        s.id_text(root)
    );
    let at = s.stage().placed(s.row_of(cam).unwrap()).at;
    assert_eq!(at, start_at);
    ex(&mut e, &mut s, "find Plaza")?;
    assert_eq!(e.selected_id(), Some(root));
    ex(&mut e, &mut s, "disable")?;
    assert_eq!(e.selected_id(), Some(root));
    assert!(!s.stage().in_use(s.row_of(cam).unwrap()));
    ex(&mut e, &mut s, "enable")?;
    assert!(s.stage().in_use(s.row_of(cam).unwrap()));
    Ok(())
}

#[test]
fn sculpt_generated_ground_uses_one_undo_per_drag_and_persists_voxel_only_writes() -> Result<()> {
    let p = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let dir = std::env::temp_dir().join(format!("lv-slab-{}", voxel_scene::IdText::mint()));
    let reg = Registry::core();
    p.package(
        &dir,
        &reg,
        &PackageOptions {
            scenes: ["waystation".into()].into(),
            ..Default::default()
        },
    )?;
    let file = Project::find(&dir)?.scene("waystation");
    let before = std::fs::read(&file)?;
    let open = || Scene::read(&file, &reg, &Overrides::default());
    let mut s = open()?;
    let mut e = Editor::default();
    e.toggle(true);
    e.mount(&s, None)?;
    let size = vk::Extent2D {
        width: 1760,
        height: 1050,
    };
    e.layout_docks(size, 1.);
    let view = e.viewport(1760, 1050, size);
    let cam = Camera {
        pos: [12.03125, 12., 14.03125].into(),
        yaw: 0.,
        pitch: -std::f32::consts::FRAC_PI_2,
        fov_y: 60f32.to_radians(),
    };
    let middle = [
        view.offset.x as f64 + view.extent.width as f64 * 0.5,
        view.offset.y as f64 + view.extent.height as f64 * 0.5,
    ];
    let top = [192, 128, 224];
    let id = s.material("gold").unwrap();
    assert!(!s.has_unsaved_changes());
    assert_eq!(s.voxels()?.voxel(top), 0);
    keys(&mut e, &mut s, &[KeyA, Slash])?;
    enter(&mut e, &mut s, "gold")?;
    keys(&mut e, &mut s, &[Enter, KeyV, KeyV])?;
    let drag = |e: &mut Editor, s: &mut Scene| -> Result<()> {
        e.move_pointer(middle);
        e.update_scale(1.);
        assert_eq!(e.brush_click(s, None, &cam, view)?, Some(false));
        assert!(e.drawing_slab());
        e.move_pointer([middle[0] + 130., middle[1] - 90.]);
        assert_eq!(s.voxels()?.voxel(top), 0, "preview dirtied the ground");
        Ok(())
    };
    drag(&mut e, &mut s)?;
    keys(&mut e, &mut s, &[Escape])?;
    assert!(!s.has_unsaved_changes());
    drag(&mut e, &mut s)?;
    let bounds = e.brush.as_ref().unwrap().bounds().unwrap();
    assert_eq!(bounds.lo[1], 8.);
    assert_eq!(bounds.hi[1], 8.0625);
    assert!(bounds.hi[0] - bounds.lo[0] > 0.4 && bounds.hi[2] - bounds.lo[2] > 0.4);
    assert!(e.release_drag(&mut s)?);
    assert!(s.has_unsaved_changes());
    assert_eq!(s.voxels()?.voxel(top), id);
    assert_eq!(s.voxels()?.voxel([192, 129, 224]), 0);
    send(&mut e, &mut s, KeyZ, None, Mods::CONTROL)?;
    assert_eq!(s.voxels()?.voxel(top), 0);
    send(&mut e, &mut s, KeyY, None, Mods::CONTROL)?;
    send(&mut e, &mut s, KeyS, None, Mods::CONTROL)?;
    assert!(!s.has_unsaved_changes());
    assert_eq!(std::fs::read(&file)?, before);
    assert_eq!(open()?.voxels()?.voxel(top), id);
    ex(&mut e, &mut s, "material pavers")?;
    keys(&mut e, &mut s, &[KeyS])?;
    e.move_pointer(middle);
    e.update_scale(1.);
    assert_eq!(e.brush_click(&mut s, None, &cam, view)?, Some(false));
    assert_eq!(e.brush.as_ref().unwrap().material_name(), "gold");
    assert!(!s.has_unsaved_changes());
    keys(&mut e, &mut s, &[KeyV, KeyV])?;
    ex(&mut e, &mut s, "brush 7")?;
    e.update_scale(1.);
    assert_eq!(e.brush_click(&mut s, None, &cam, view)?, Some(true));
    assert_eq!(s.voxels()?.voxel([192, 132, 224]), id);
    assert_eq!(s.voxels()?.voxel([195, 135, 227]), 0);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn switching_documents_protects_edits_and_restores_focus() -> Result<()> {
    use crate::viewer::documents::Action as Document;
    let p = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let dir = std::env::temp_dir().join(format!("lv-files-{}", voxel_scene::IdText::mint()));
    let reg = Registry::core();
    p.package(
        &dir,
        &reg,
        &PackageOptions {
            scenes: ["waystation".into(), "yard".into()].into(),
            ..Default::default()
        },
    )?;
    let file = Project::find(&dir)?.scene("waystation");
    let open = || Scene::read(&file, &reg, &Overrides::default());
    let mut s = open()?;
    let mut e = Editor::default();
    e.toggle(true);
    e.mount(&s, None)?;
    e.layout_docks(
        vk::Extent2D {
            width: 1760,
            height: 1050,
        },
        1.,
    );
    e.studio.state.sizes.solo = true;
    e.focus_dock(Focus::Viewport);
    let ctrl = |e: &mut Editor, s: &mut Scene, k| send(e, s, k, None, Mods::CONTROL);
    let take = |e: &mut Editor, s: &mut Scene, k, mods| -> Result<Option<Document>> {
        match e.dock_key(s, None, k, None, mods, false)? {
            Some(Request::Document(doc)) => Ok(Some(doc)),
            Some(Request::Handled) => Ok(None),
            _ => anyhow::bail!("unexpected key routing for {k:?}"),
        }
    };
    ctrl(&mut e, &mut s, KeyO)?;
    assert!(!e.studio.state.sizes.solo);
    assert!(e.can_start_play().is_err());
    assert!(!e.import_dropped(&s, Path::new("ghost.vox"))?);
    keys(&mut e, &mut s, &[Tab, Tab, Escape])?;
    assert!(e.studio.state.sizes.solo);
    assert_eq!(e.studio.state.focus, Focus::Viewport);
    ctrl(&mut e, &mut s, KeyN)?;
    ctrl(&mut e, &mut s, KeyJ)?;
    send(&mut e, &mut s, KeyX, Some("Gallery"), Mods::empty())?;
    assert_eq!(
        take(&mut e, &mut s, Enter, Mods::empty())?,
        Some(Document::Create {
            recipe: "core:empty".into(),
            name: "Gallery".into()
        })
    );
    let original = std::fs::read(&file)?;
    ex(&mut e, &mut s, "find second")?;
    ex(&mut e, &mut s, "disable")?;
    assert!(s.has_unsaved_changes());
    ctrl(&mut e, &mut s, KeyO)?;
    enter(&mut e, &mut s, "yard")?;
    assert!(e.studio.state.files.as_ref().unwrap().confirming());
    assert_eq!(take(&mut e, &mut s, KeyD, Mods::CONTROL)?, None);
    assert_eq!(take(&mut e, &mut s, Escape, Mods::empty())?, None);
    assert!(e.studio.state.files.is_none());
    assert!(s.has_unsaved_changes());
    ex(&mut e, &mut s, "reload")?;
    assert_eq!(
        take(&mut e, &mut s, KeyD, Mods::empty())?,
        Some(Document::Reload)
    );
    // A discard authorizes the switch. A failed replacement must leave
    // the in-memory scene dirty and the original bytes untouched.
    assert!(s.has_unsaved_changes());
    assert_eq!(std::fs::read(&file)?, original);
    send(&mut e, &mut s, KeyS, None, Mods::CONTROL | Mods::SHIFT)?;
    send(&mut e, &mut s, KeyQ, Some("Branch"), Mods::empty())?;
    assert_eq!(
        take(&mut e, &mut s, Enter, Mods::empty())?,
        Some(Document::SaveAs("Branch".into()))
    );
    assert!(s.has_unsaved_changes());
    ex(&mut e, &mut s, "e yard")?;
    assert_eq!(
        take(&mut e, &mut s, KeyS, Mods::empty())?,
        Some(Document::Open("yard".into()))
    );
    assert!(!s.has_unsaved_changes());
    let reopened = open()?;
    assert!(!reopened
        .stage()
        .in_use(reopened.stage().row("second").unwrap()));
    assert!(matches!(
        e.request_document(&s, Document::Quit, false),
        Request::Document(Document::Quit)
    ));
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

pub(super) fn starter(template: &str) -> Result<(std::path::PathBuf, Scene, Editor, vk::Rect2D, Camera)> {
    let dir = std::env::temp_dir().join(format!("lv-start-{}", voxel_scene::IdText::mint()));
    std::fs::create_dir(&dir)?;
    std::fs::write(
        dir.join("project.ron"),
        r#"(format:1,name:"test",cache:"cache",scenes:"scenes")"#,
    )?;
    let p = Project::find(&dir)?;
    let reg = Registry::core();
    let file = p.create_scene(&reg, template, "start")?;
    let s = Scene::read(&file, &reg, &Overrides::default())?;
    let mut e = Editor::default();
    e.toggle(true);
    e.mount(&s, None)?;
    let size = vk::Extent2D {
        width: 1760,
        height: 1050,
    };
    e.layout_docks(size, 1.);
    let view = e.viewport(size.width, size.height, size);
    e.move_pointer([
        view.offset.x as f64 + view.extent.width as f64 * 0.5,
        view.offset.y as f64 + view.extent.height as f64 * 0.5,
    ]);
    e.update_scale(1.);
    let cam = Camera {
        pos: [-2.03125, 12., 3.03125].into(),
        yaw: 0.,
        pitch: -std::f32::consts::FRAC_PI_2,
        fov_y: 60f32.to_radians(),
    };
    Ok((dir, s, e, view, cam))
}

#[test]
fn build_in_empty_space_stack_on_solids_and_never_carve_the_guide() -> Result<()> {
    let (dir, mut s, mut e, view, cam) = starter("core:empty")?;
    assert_eq!(e.work_plane(), Some(Default::default()));
    ex(&mut e, &mut s, "grid y -1.03")?;
    assert_eq!(e.work_plane().unwrap().level, -16);
    assert!(ex(&mut e, &mut s, "grid z NaN").is_err());
    keys(&mut e, &mut s, &[Escape])?;
    ex(&mut e, &mut s, "material clay")?;
    ex(&mut e, &mut s, "brush 1")?;
    e.update_scale(1.);
    let stamp = |e: &mut Editor, s: &mut Scene| -> Result<bool> {
        e.update_scale(1.);
        e.brush_click(s, None, &cam, view)?.context("not brushing")
    };
    keys(&mut e, &mut s, &[KeyX])?;
    assert!(!stamp(&mut e, &mut s)?, "no surface to carve");
    keys(&mut e, &mut s, &[KeyX, Backslash])?;
    assert!(!stamp(&mut e, &mut s)?, "no surface with guide hidden");
    assert!(!s.has_unsaved_changes());
    keys(&mut e, &mut s, &[Backslash])?;
    let clay = s.material("clay").unwrap();
    for y in [-16, -15] {
        assert!(stamp(&mut e, &mut s)?);
        assert_eq!(s.voxels()?.voxel([-33, y, 48]), clay);
    }
    keys(&mut e, &mut s, &[Escape])?;
    ex(&mut e, &mut s, "grid y 0")?;
    ex(&mut e, &mut s, "place column")?;
    e.update_scale(1.);
    e.update_asset_preview(&s, None, &cam, view)?;
    let ghost = e.palette.as_ref().unwrap().bounds().unwrap();
    assert_eq!(ghost.lo[1], 0.);
    assert_eq!(e.asset_click(&mut s, None, &cam, view)?, Some(true));
    assert_eq!(s.placed_bounds(e.selected_id().unwrap())?, Some(ghost));
    s.save()?;
    let loaded = Scene::read(s.root_file(), s.registry(), &Default::default())?;
    assert_eq!(loaded.voxels()?.voxel([-33, -15, 48]), clay);
    assert_eq!(loaded.voxels()?.voxel([0, -1, 0]), 0);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn edit_registered_world_cancel_undo_redo_and_reopen_with_authored_voxels() -> Result<()> {
    let (dir, mut s, mut e, view, cam) = starter("core:flat")?;
    ex(&mut e, &mut s, "sculpt edits")?;
    ex(&mut e, &mut s, "material jade")?;
    ex(&mut e, &mut s, "brush 1")?;
    e.update_scale(1.);
    assert_eq!(e.brush_click(&mut s, None, &cam, view)?, Some(true));
    let voxel = [-33, 0, 48];
    let jade = s.material("jade").unwrap();
    assert_eq!(s.voxels()?.voxel(voxel), jade);
    keys(&mut e, &mut s, &[Escape, KeyO])?;
    let top = |s: &Scene| -> Result<f64> {
        Ok(s.generator_parameters()?
            .fields
            .get("top_m")
            .unwrap()
            .into_rust::<f64>()?)
    };
    keys(&mut e, &mut s, &[KeyI])?;
    assert_eq!(
        e.studio.state.input.as_ref().unwrap().prompt,
        Prompt::Parameter(0)
    );
    assert!(enter(&mut e, &mut s, "(bad: 1)").is_err());
    assert!(!e.rebuilding());
    keys(&mut e, &mut s, &[Escape, Enter])?;
    enter(&mut e, &mut s, "-1.25")?;
    let abandoned = e.take_rebuild().unwrap().run()?;
    assert_eq!(top(abandoned.scene())?, -1.25);
    assert_eq!(top(&s)?, 0.);
    drop(abandoned);
    e.cancel_rebuild("cancelled".into());
    ex(&mut e, &mut s, "generate base.top_m -2")?;
    let apply = |e: &mut Editor, s: &mut Scene| -> Result<()> {
        let (undo, model) = e
            .take_rebuild()
            .context("missing rebuild")?
            .run()?
            .install(s)?;
        e.finish_rebuild(s, undo, model);
        assert_eq!(s.voxels()?.voxel(voxel), jade);
        Ok(())
    };
    apply(&mut e, &mut s)?;
    assert_eq!(top(&s)?, -2.);
    keys(&mut e, &mut s, &[KeyU])?;
    apply(&mut e, &mut s)?;
    assert_eq!(top(&s)?, 0.);
    send(&mut e, &mut s, KeyR, None, Mods::CONTROL)?;
    apply(&mut e, &mut s)?;
    assert_eq!(top(&s)?, -2.);
    ex(&mut e, &mut s, "gen surface lapis")?;
    apply(&mut e, &mut s)?;
    assert_eq!(
        s.voxels()?.voxel([-33, -33, 48]),
        s.material("lapis").unwrap()
    );
    keys(&mut e, &mut s, &[Escape])?;
    assert!(e.studio.state.world.is_none());
    ex(&mut e, &mut s, "w")?;
    let stored = Scene::read(s.root_file(), s.registry(), &Default::default())?;
    assert_eq!(top(&stored)?, -2.);
    assert_eq!(stored.voxels()?.voxel(voxel), jade);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn visual_range_preserves_branch_roots_and_history_selection() -> Result<()> {
    let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let mut s = Scene::read(
        &project.scene("waystation"),
        &Registry::core(),
        &Overrides::default(),
    )?;
    let mut e = Editor::default();
    e.toggle(true);
    e.mount(&s, None)?;
    e.layout_docks(
        vk::Extent2D {
            width: 1750,
            height: 990,
        },
        1.,
    );
    let [a, b, c] = ["first", "second", "third"].map(|id| s.id(id).unwrap());
    let light = s.id("first/lamp/light").unwrap();
    let position = |s: &Scene, id| glam::DVec3::from(s.stage().placed(s.row_of(id).unwrap()).at);
    let before = position(&s, light);
    let rows = s.stage().entities().len();
    send(&mut e, &mut s, Digit1, None, Mods::CONTROL)?;
    keys(&mut e, &mut s, &[KeyV, KeyJ, KeyJ])?;
    assert_eq!(e.selection_ids(), [a, b, c]);
    keys(&mut e, &mut s, &[KeyK])?;
    assert_eq!(e.selection_ids(), [a, b]);
    keys(&mut e, &mut s, &[KeyV])?;
    assert!(!e.group.visual);
    send(&mut e, &mut s, KeyD, None, Mods::CONTROL)?;
    let copies = e.selection_ids();
    assert_eq!(copies.len(), 2);
    assert!(!copies.contains(&a) && !copies.contains(&b));
    assert!(s.stage().entities().len() > rows + 2);
    send(&mut e, &mut s, KeyZ, None, Mods::CONTROL)?;
    assert_eq!(e.selection_ids(), [a, b]);
    assert_eq!(s.stage().entities().len(), rows);
    send(&mut e, &mut s, KeyY, None, Mods::CONTROL)?;
    assert_eq!(e.selection_ids(), copies);
    keys(&mut e, &mut s, &[Delete])?;
    assert_eq!(s.stage().entities().len(), rows);
    assert!(e.selection_ids().is_empty());
    send(&mut e, &mut s, KeyZ, None, Mods::CONTROL)?;
    assert_eq!(e.selection_ids(), copies);
    send(&mut e, &mut s, KeyZ, None, Mods::CONTROL)?;
    e.combine_selection(&s, None, vec![light], Mods::SHIFT)?;
    assert_eq!(e.selection_ids(), [a, b, light]);
    assert_eq!(e.group.outlines.len(), 2);
    send(&mut e, &mut s, Digit2, None, Mods::CONTROL)?;
    keys(&mut e, &mut s, &[ArrowRight])?;
    assert!((position(&s, light) - before).abs_diff_eq(glam::DVec3::X * 0.0625, 1e-6));
    assert_eq!(position(&s, b).x, 32.0625);
    assert_eq!(position(&s, c).x, 38.125);
    e.combine_selection(&s, None, vec![b], Mods::CONTROL)?;
    assert_eq!(e.selection_ids(), [a, light]);
    send(&mut e, &mut s, KeyZ, None, Mods::CONTROL)?;
    assert_eq!(e.selection_ids(), [a, b, light]);
    assert_eq!(position(&s, light), before);
    keys(&mut e, &mut s, &[Escape])?;
    assert_eq!(e.selection_ids(), [light]);
    Ok(())
}

#[test]
fn drag_rectangle_uses_offset_viewport_and_promotes_linked_members() -> Result<()> {
    let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let s = Scene::read(
        &project.scene("waystation"),
        &Registry::core(),
        &Overrides::default(),
    )?;
    let mut e = Editor::default();
    e.toggle(true);
    e.mount(&s, None)?;
    e.update_scale(1.0);
    let cam = Camera {
        pos: glam::DVec3::new(32., 10., 14.),
        yaw: 90f32.to_radians(),
        pitch: 0.,
        fov_y: 45f32.to_radians(),
    };
    let shown = vk::Rect2D {
        offset: vk::Offset2D { x: 310, y: 85 },
        extent: vk::Extent2D {
            width: 1300,
            height: 810,
        },
    };
    let drag = |e: &mut Editor, a, b, mods| -> Result<()> {
        e.move_pointer(a);
        e.press_selection(&s, None, &cam, shown, mods)?;
        assert!(e.marquee.is_some());
        e.move_pointer(b);
        e.release_selection(&s, None)
    };
    let [a, b, c] = ["first", "second", "third"].map(|id| s.id(id).unwrap());
    drag(&mut e, [314., 90.], [1800., 1000.], Mods::empty())?;
    assert_eq!(e.selection_ids(), [a, b, c]);
    // Thin horizontal strip crosses pillars. No complete part fits inside it.
    drag(&mut e, [310., 490.], [1600., 494.], Mods::empty())?;
    assert!(e.selection_ids().is_empty());
    drag(&mut e, [1600., 494.], [310., 490.], Mods::empty())?;
    assert_eq!(e.selection_ids(), [a, b, c]);
    drag(&mut e, [1050., 494.], [865., 490.], Mods::CONTROL)?;
    assert_eq!(e.selection_ids(), [a, c]);
    e.move_pointer([320., 88.]);
    e.press_selection(&s, None, &cam, shown, Mods::empty())?;
    e.move_pointer([920., 860.]);
    assert!(e.cancel_drag());
    e.release_selection(&s, None)?;
    assert_eq!(e.selection_ids(), [a, c]);
    Ok(())
}

#[test]
fn named_group_precise_moves_and_reparent_from_the_prompt() -> Result<()> {
    let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let mut s = Scene::read(
        &project.scene("waystation"),
        &Registry::core(),
        &Overrides::default(),
    )?;
    let mut e = Editor::default();
    e.toggle(true);
    e.mount(&s, None)?;
    e.layout_docks(
        vk::Extent2D {
            width: 1750,
            height: 990,
        },
        1.,
    );
    let ids = ["first", "second"].map(|id| s.id(id).unwrap());
    let at = |s: &Scene, name: &str| s.stage().placed(s.stage().row(name).unwrap()).at;
    ex(&mut e, &mut s, "select first, second")?;
    assert_eq!(e.selection_ids(), ids);
    ex(&mut e, &mut s, "move 0.25 0.125 -2")?;
    assert_eq!(at(&s, "second"), [32.25, 8.125, 30.]);
    ex(&mut e, &mut s, "group West gates")?;
    let parent = e.selected_id().unwrap();
    assert_eq!(
        s.stage().entities()[s.row_of(parent).unwrap()].name,
        "West gates"
    );
    let center = glam::DVec3::from(s.stage().placed(s.row_of(parent).unwrap()).at);
    ex(&mut e, &mut s, "rotate y 90")?;
    ex(&mut e, &mut s, "scale 0.5")?;
    let expected = center
        + glam::DQuat::from_rotation_y(std::f64::consts::FRAC_PI_2)
            * (glam::DVec3::new(32.25, 8.125, 30.) - center)
            * 0.5;
    assert!(expected.abs_diff_eq(at(&s, "second").into(), 1e-5));
    send(&mut e, &mut s, KeyG, None, Mods::SHIFT | Mods::CONTROL)?;
    assert_eq!(e.selection_ids(), ids);
    ex(&mut e, &mut s, "parent third")?;
    assert!(expected.abs_diff_eq(at(&s, "second").into(), 1e-5));
    for id in ids {
        assert_eq!(
            s.stage().entities()[s.row_of(id).unwrap()]
                .parent
                .as_ref()
                .unwrap()
                .0,
            "third"
        );
    }
    ex(&mut e, &mut s, "undo")?;
    assert_eq!(e.selection_ids(), ids);
    ex(&mut e, &mut s, "undo")?;
    assert_eq!(e.selected_id(), Some(parent));
    Ok(())
}

#[test]
fn create_tint_emit_cancel_rebuild_paint_copy_and_recover_a_material() -> Result<()> {
    use crate::viewer::documents::Action as Document;
    let (dir, mut s, mut e, view, cam) = starter("core:flat")?;
    let apply = |e: &mut Editor, s: &mut Scene| -> Result<()> {
        let (undo, model) = e
            .take_rebuild()
            .context("missing palette rebuild")?
            .run()?
            .install(s)?;
        e.finish_rebuild(s, undo, model);
        Ok(())
    };
    let name = "fox orange";
    send(&mut e, &mut s, KeyM, None, Mods::SHIFT)?;
    enter(&mut e, &mut s, name)?;
    keys(&mut e, &mut s, &[KeyJ, KeyI])?;
    assert!(enter(&mut e, &mut s, "invalid").is_err());
    keys(&mut e, &mut s, &[Escape, KeyI])?;
    enter(&mut e, &mut s, "#ef8d32")?;
    keys(&mut e, &mut s, &[KeyJ, KeyJ, KeyL, KeyJ, Enter])?;
    enter(&mut e, &mut s, "0.8")?;
    assert!(!s.has_unsaved_changes());
    assert_eq!(
        e.request_document(&s, Document::Reload, false),
        Request::Handled
    );
    assert!(e.can_start_play().is_err());
    send(&mut e, &mut s, Enter, None, Mods::CONTROL)?;
    assert!(e.take_rebuild().is_some());
    e.cancel_rebuild("cancelled".into());
    assert!(!s.has_unsaved_changes());
    assert!(s.material(name).is_none());
    send(&mut e, &mut s, KeyB, None, Mods::CONTROL)?;
    apply(&mut e, &mut s)?;
    assert!(e.studio.state.material.is_none());
    let def = s.material_definition(name)?;
    assert_eq!(color::hex(def.material().albedo), "#EF8D32");
    assert!(matches!(def.look, voxel_scene::kinds::Look::Solid { .. }));
    assert_eq!(def.emission, 0.8);
    assert_eq!(e.brush.as_ref().unwrap().material_name(), name);
    e.update_scale(1.);
    assert_eq!(e.brush_click(&mut s, None, &cam, view)?, Some(true));
    let point = [-33, 0, 48];
    assert_eq!(s.voxels()?.voxel(point), def.id);
    keys(&mut e, &mut s, &[KeyM, KeyJ, KeyJ, KeyJ, KeyI])?;
    enter(&mut e, &mut s, "2.5")?;
    send(&mut e, &mut s, Enter, None, Mods::CONTROL)?;
    assert!(!e.rebuilding());
    e.studio.state.update(&s, None, &[]);
    assert_eq!(
        e.studio.state.gallery.get(),
        Some(&(Filter::Materials, name.into()))
    );
    assert_eq!(s.material_definition(name)?.emission, 2.5);
    keys(&mut e, &mut s, &[KeyU])?;
    assert_eq!(s.material_definition(name)?, def);
    ex(&mut e, &mut s, "editmat fox orange")?;
    send(&mut e, &mut s, KeyD, None, Mods::CONTROL)?;
    enter(&mut e, &mut s, "autumn")?;
    send(&mut e, &mut s, Enter, None, Mods::CONTROL)?;
    apply(&mut e, &mut s)?;
    let copy = s.material_definition("autumn")?;
    assert_eq!(copy.look, def.look);
    assert_ne!(copy.id, def.id);
    ex(&mut e, &mut s, "w")?;
    let reopened = Scene::read(s.root_file(), s.registry(), &Default::default())?;
    assert_eq!(reopened.material_definition(name)?, def);
    assert_eq!(reopened.voxels()?.voxel(point), def.id);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn color_nudge_scrub_release_cancel_and_revert_have_single_history_edges() -> Result<()> {
    use controls::Control;
    use voxel_scene::effects::Light;
    let (dir, mut s, mut e, _, cam) = starter("core:flat")?;
    e.studio.state.camera = Some(cam);
    ex(&mut e, &mut s, "new empty Lantern")?;
    let id = e.selected_id().unwrap();
    ex(&mut e, &mut s, "add Light")?;
    send(&mut e, &mut s, Digit3, None, Mods::CONTROL)?;
    let light = |scene: &Scene| scene.typed::<Light>(id).unwrap().clone();
    // The field order ends with color, intensity and radius.
    keys(&mut e, &mut s, &[End, KeyK, KeyK, KeyI])?;
    enter(&mut e, &mut s, "2 0.4 0.9")?;
    let hdr = light(&s);
    keys(&mut e, &mut s, &[Enter])?;
    assert!(e.studio.state.control.is_some());
    send(&mut e, &mut s, KeyL, None, Mods::SHIFT)?;
    assert_eq!(light(&s), hdr);
    keys(&mut e, &mut s, &[Enter])?;
    assert_ne!(light(&s), hdr);
    assert!((light(&s).color.into_iter().fold(0., f32::max) - 2.).abs() < 0.001);
    keys(&mut e, &mut s, &[KeyU])?;
    assert_eq!(light(&s), hdr);
    keys(&mut e, &mut s, &[KeyJ, ArrowRight])?;
    assert!((light(&s).intensity - 1.1).abs() < 0.0001);
    keys(&mut e, &mut s, &[KeyJ])?;
    let i = e.studio.state.inspector.cursor;
    let p = e.cursor.unwrap();
    e.control(&mut s, Control::Drag(i))?;
    e.dock_motion([p[0] + 56., p[1]]);
    e.dock_motion([p[0] + 96., p[1]]);
    assert_eq!(light(&s).radius_m, 8.);
    assert!(e.pointer_up(&mut s, None)?);
    assert_eq!(light(&s).radius_m, 14.);
    keys(&mut e, &mut s, &[KeyU])?;
    assert_eq!(light(&s).radius_m, 8.);
    keys(&mut e, &mut s, &[KeyK])?;
    let i = e.studio.state.inspector.cursor;
    e.control(&mut s, Control::Drag(i))?;
    e.dock_motion([p[0] + 100., p[1]]);
    keys(&mut e, &mut s, &[Escape])?;
    assert!(!e.pointer_up(&mut s, None)?);
    assert!((light(&s).intensity - 1.1).abs() < 0.0001);
    keys(&mut e, &mut s, &[Backspace])?;
    assert_eq!(light(&s).intensity, 1.);
    keys(&mut e, &mut s, &[KeyU])?;
    assert!((light(&s).intensity - 1.1).abs() < 0.0001);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn component_choices_retain_custom_marker_values_and_restore_saved_identity() -> Result<()> {
    use voxel_scene::audio::{AudioEmitter, Playback};
    let p = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let mut s = Scene::read(
        &p.scene("footsteps"),
        &Registry::core(),
        &Overrides::default(),
    )?;
    let mut e = Editor::default();
    e.toggle(true);
    e.mount(&s, None)?;
    e.layout_docks(
        vk::Extent2D {
            width: 1760,
            height: 1050,
        },
        1.,
    );
    ex(&mut e, &mut s, "find boot.left")?;
    let id = e.selected_id().unwrap();
    let playback = |s: &Scene| s.typed::<AudioEmitter>(id).unwrap().playback.clone();
    let original = playback(&s);
    assert!(matches!(original, Playback::OnMarker(_)));
    send(&mut e, &mut s, Digit3, None, Mods::CONTROL)?;
    keys(&mut e, &mut s, &[End, KeyK, KeyK, Enter, Enter])?;
    assert_eq!(playback(&s), original);
    assert!(!s.has_unsaved_changes());
    // The menu includes actual events from the animated ancestor.
    keys(&mut e, &mut s, &[Enter, End, Enter])?;
    assert_eq!(playback(&s), Playback::OnMarker("foot.right".into()));
    keys(&mut e, &mut s, &[KeyU, Enter, Home, KeyJ, Enter])?;
    assert_eq!(playback(&s), Playback::Loop);
    keys(&mut e, &mut s, &[KeyU, KeyK, Enter, End, Enter])?;
    assert_eq!(playback(&s), original);
    assert_eq!(s.typed::<AudioEmitter>(id).unwrap().sound, "boot.right");
    keys(&mut e, &mut s, &[KeyU])?;
    assert!(!s.has_unsaved_changes());
    Ok(())
}

#[test]
fn moving_between_docks_matches_a_fresh_full_redraw() -> Result<()> {
    let (dir, mut s, mut e, _, cam) = starter("core:flat")?;
    // Compare the same content. A thumbnail completing between the
    // partial and full draws legitimately changes the gallery pixels.
    e.paint_docks(&s, &cam);
    e.studio.state.gallery.tiles.wait_for_page()?;
    for &p in &[
        [34., 74.],
        [304., 73.],
        [75., 201.],
        [1550., 251.],
        [464., 802.],
        [379., 911.],
        [921., 24.],
        [851., 544.],
    ] {
        e.paint_docks(&s, &cam);
        e.dock_motion(p);
        e.paint_docks(&s, &cam);
        let partial = e.studio.docks.each_ref().map(|dock| dock.pixels().to_vec());
        e.studio.state.dirty = true;
        e.paint_docks(&s, &cam);
        for (i, (d, before)) in e.studio.docks.iter().zip(partial).enumerate() {
            assert!(d.pixels() == before, "hover {p:?} stale dock {i}");
        }
    }
    ex(&mut e, &mut s, "editmat clay")?;
    e.paint_docks(&s, &cam);
    e.cursor = Some([1588., 207.]);
    e.material_control(&mut s, material::Control::Pick(color::Axis::Tone))?;
    e.paint_docks(&s, &cam);
    let mut redraw = [0; 6];
    for i in 1..5 {
        let versions = e.studio.docks.each_ref().map(|d| d.test_version());
        e.dock_motion([1588. + i as f64 * 10., 234.]);
        e.paint_docks(&s, &cam);
        for (j, dock) in e.studio.docks.iter().enumerate() {
            if dock.test_version() != versions[j] {
                redraw[j] += 1;
            }
        }
    }
    assert_eq!(redraw, [0, 0, 0, 4, 0, 0]);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
#[ignore = "CPU timing of the rasterized editor panels"]
fn profile_inspector_during_a_color_drag() -> Result<()> {
    let p = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let mut s = Scene::read(
        &p.scene("waystation"),
        &Registry::core(),
        &Overrides::default(),
    )?;
    let mut e = Editor::default();
    e.toggle(true);
    e.mount(&s, None)?;
    let cam = Camera {
        pos: s.start().at.into(),
        yaw: 0.,
        pitch: 0.,
        fov_y: 1.,
    };
    e.layout_docks(
        vk::Extent2D {
            width: 2560,
            height: 1440,
        },
        1.25,
    );
    ex(&mut e, &mut s, "editmat warm")?;
    e.cursor = Some([2230., 213.]);
    e.material_control(&mut s, material::Control::Pick(color::Axis::Tone))?;
    e.paint_docks(&s, &cam);
    for all in [true, false, true, false] {
        let mut samples = Vec::new();
        for i in 0..330 {
            let t = Instant::now();
            e.dock_motion([2110. + (i * 7 % 400) as f64, 190. + (i * 3 % 120) as f64]);
            e.studio.state.dirty |= all;
            e.paint_docks(&s, &cam);
            if i >= 30 {
                samples.push(t.elapsed().as_secs_f64() * 1000.);
            }
        }
        samples.sort_by(f64::total_cmp);
        eprintln!(
            "2560x1440 paint all={all} n=300 p50={:.3} p99={:.3} ms",
            samples[150], samples[297]
        );
    }
    Ok(())
}

#[test]
fn menus_share_commands_hit_before_docks_and_leave_outside_clicks_unused() -> Result<()> {
    let (dir, mut scene, mut editor, _, cam) = starter("core:flat")?;
    let e = &mut editor;
    let s = &mut scene;
    e.paint_docks(s, &cam);
    let count = s.stage().entities().len();
    keys(e, s, &[F10, KeyL, KeyL, KeyJ, KeyJ])?;
    e.paint_docks(s, &cam);
    assert_eq!(e.studio.state.menu.as_ref().unwrap().tab, menu::Tab::Create);
    // This item overlaps the scene. It must not move the camera.
    let rect = e
        .studio
        .state
        .menu
        .as_ref()
        .unwrap()
        .area(e.studio.state.layout);
    e.cursor = Some([rect.x as f64 + 57., rect.y as f64 + 107.]);
    assert!(matches!(
        e.studio.action(e.cursor.unwrap()),
        Some(Action::MenuRow(2))
    ));
    assert_eq!(
        e.dock_pointer(s, None, Mods::empty())?,
        Some(Request::Changed)
    );
    let lamp = e.selected_id().context("no light")?;
    assert!(s.typed::<voxel_scene::effects::Light>(lamp).is_some());
    assert_eq!(s.stage().entities().len(), count + 1);
    e.paint_docks(s, &cam);
    for y in 110..620 {
        let p = [80., y as f64];
        if matches!(e.studio.action(p),Some(Action::Entity(id)) if *id==lamp) {
            e.cursor = Some(p);
            break;
        }
    }
    assert_eq!(e.dock_context(s, None)?, Some(Request::Handled));
    assert_eq!(
        e.studio.state.menu.as_ref().unwrap().tab,
        menu::Tab::Selection
    );
    keys(e, s, &[End, Enter])?;
    assert_eq!(s.stage().entities().len(), count);
    send(e, s, KeyE, None, Mods::ALT)?;
    keys(e, s, &[Enter])?;
    assert_eq!(s.stage().entities().len(), count + 1);
    keys(e, s, &[F10])?;
    e.paint_docks(s, &cam);
    e.cursor = Some([700., 322.]);
    assert_eq!(
        e.dock_pointer(s, None, Mods::empty())?,
        Some(Request::Handled)
    );
    assert!(!e.dock_text_input());
    assert_eq!(e.dock_pointer(s, None, Mods::empty())?, None);
    send(e, s, F10, None, Mods::SHIFT)?;
    e.layout_docks(
        vk::Extent2D {
            width: 700,
            height: 300,
        },
        1.,
    );
    e.paint_docks(s, &cam);
    let rect = e
        .studio
        .state
        .menu
        .as_ref()
        .unwrap()
        .area(e.studio.state.layout);
    assert!(rect.x + rect.w as i32 <= 700 && rect.y + rect.h as i32 <= 300);
    keys(e, s, &[Escape])?;
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn counts_target_visible_rows_survive_shift_and_do_one_selection() -> Result<()> {
    let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let mut scene = Scene::read(
        &project.scene("waystation"),
        &Registry::core(),
        &Overrides::default(),
    )?;
    let mut editor = Editor::default();
    let e = &mut editor;
    let s = &mut scene;
    e.toggle(true);
    e.mount(s, None)?;
    e.layout_docks(
        vk::Extent2D {
            width: 1750,
            height: 850,
        },
        1.,
    );
    let [a, b, c] = ["first", "second", "third"].map(|n| s.id(n).unwrap());
    keys(e, s, &[KeyH, Digit3, ShiftLeft])?;
    send(e, s, KeyG, None, Mods::SHIFT)?;
    assert_eq!(e.selected_id(), Some(a));
    keys(e, s, &[KeyV, Digit2, KeyJ, KeyV])?;
    assert_eq!(e.selection_ids(), [a, b, c]);
    keys(e, s, &[Escape, Digit3, KeyG, KeyG])?;
    assert_eq!(e.selected_id(), Some(a));
    keys(e, s, &[KeyZ, ShiftLeft])?;
    send(e, s, KeyR, None, Mods::SHIFT)?;
    keys(e, s, &[KeyJ])?;
    assert_ne!(e.selected_id(), Some(b), "expected a prefab member");
    keys(e, s, &[KeyZ])?;
    send(e, s, KeyM, None, Mods::SHIFT)?;
    assert_eq!(e.selected_id(), Some(a));
    keys(e, s, &[Numpad2, KeyJ, Digit9, Escape])?;
    assert_eq!(e.selected_id(), Some(c));
    assert_eq!(e.studio.state.focus, Focus::Tree);
    ex(e, s, "4")?;
    assert_eq!(e.selected_id(), Some(b));
    keys(e, s, &[KeyC, Home, Digit2, KeyL])?;
    assert_eq!(e.studio.state.inspector.cursor, 2);
    keys(e, s, &[KeyA, Home, Digit2, KeyL])?;
    assert_eq!(e.studio.state.gallery.selected, 2);
    keys(e, s, &[Digit2, KeyG, KeyG])?;
    assert_eq!(e.studio.state.gallery.selected, 1);
    keys(e, s, &[Slash])?;
    send(e, s, Digit3, Some("3"), Mods::empty())?;
    assert_eq!(e.studio.state.gallery.query, "3");
    Ok(())
}

#[test]
fn click_drag_and_replace_text_do_not_reopen_the_field_or_commit_until_enter() -> Result<()> {
    let (dir, mut s, mut e, _, cam) = starter("core:flat")?;
    let (e, s) = (&mut e, &mut s);
    e.paint_docks(s, &cam);
    ex(e, s, "new empty Velvet")?;
    let id = e.selected_id().unwrap();
    keys(e, s, &[Home, KeyI])?;
    e.paint_docks(s, &cam);
    let mut points = [None, None];
    let r = e.studio.state.layout.inspector;
    'find: for y in r.y..r.y + (r.h.min(350) as i32) {
        for x in r.x..r.x + r.w as i32 {
            let p = [x as f64, y as f64];
            match e.studio.action(p) {
                Some(Action::Caret(1)) => points[0] = Some(p),
                Some(Action::Caret(5)) => {
                    points[1] = Some(p);
                    break 'find;
                }
                _ => {}
            }
        }
    }
    e.cursor = Some(points[0].context("caret 1 missing")?);
    assert_eq!(
        e.dock_pointer(s, None, Mods::empty())?,
        Some(Request::Handled)
    );
    e.dock_motion(points[1].context("caret 5 missing")?);
    e.dock_release();
    assert_eq!(
        e.studio.state.input.as_ref().unwrap().line.selection(),
        1..5
    );
    send(e, s, KeyO, Some("aul"), Mods::empty())?;
    let name = |scene: &Scene| {
        scene.stage().entities()[scene.row_of(id).unwrap()]
            .name
            .clone()
    };
    assert_eq!(name(s), "Velvet");
    keys(e, s, &[Enter])?;
    assert_eq!(name(s), "Vault");
    keys(e, s, &[KeyU])?;
    assert_eq!(name(s), "Velvet");
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn dragging_from_assets_is_one_transaction_with_custom_orientation_and_repeat() -> Result<()> {
    let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let mut s = Scene::read(
        &project.scene("waystation"),
        &Registry::core(),
        &Overrides::default(),
    )?;
    let mut e = Editor::default();
    e.toggle(true);
    e.mount(&s, None)?;
    e.layout_docks(
        vk::Extent2D {
            width: 1760,
            height: 1050,
        },
        1.,
    );
    let cam = Camera {
        pos: [15., 14., 20.].into(),
        yaw: 0.,
        pitch: -1.3,
        fov_y: 60f32.to_radians(),
    };
    let e = &mut e;
    let s = &mut s;
    let before = s.stage().entities().len();
    let down = |e: &mut Editor, s: &mut Scene| -> Result<()> {
        e.paint_docks(s, &cam);
        e.move_pointer([345., 870.]);
        assert!(matches!(
            e.studio.action(e.cursor.unwrap()),
            Some(Action::Asset(0))
        ));
        assert_eq!(
            e.dock_pointer(s, None, Mods::empty())?,
            Some(Request::Handled)
        );
        Ok(())
    };
    let drag = |e: &mut Editor, p| {
        e.dock_motion(p);
        e.move_pointer(p);
    };
    down(e, s)?;
    drag(e, [795., 597.]);
    keys(e, s, &[Escape])?;
    assert!(!e.pointer_up(s, None)?);
    assert_eq!(e.history_depth(), (0, 0));
    down(e, s)?;
    drag(e, [795., 597.]);
    // Test a press and release before the next presentation.
    assert!(e.pointer_up(s, None)?);
    assert_eq!(e.history_depth(), (1, 0));
    assert_eq!(s.stage().entities().len(), before + 1);
    keys(e, s, &[KeyU])?;
    down(e, s)?;
    assert!(!e.pointer_up(s, None)?);
    keys(e, s, &[KeyY])?;
    enter(e, s, "31.5")?;
    keys(e, s, &[BracketRight, KeyT, KeyS, KeyS, PageUp])?;
    for p in [[700., 693.], [921., 550.]] {
        e.move_pointer(p);
        e.update_scale(1.);
        let view = e.studio.state.layout.displayed();
        e.update_asset_preview(s, None, &cam, view)?;
        let (_, pose) = e
            .palette
            .as_ref()
            .unwrap()
            .oriented_box(s.frame().voxel_m)
            .unwrap();
        assert_eq!(e.asset_click(s, None, &cam, view)?, Some(true));
        let t = s.typed::<Transform>(e.selected_id().unwrap()).unwrap();
        assert_eq!(t.at, pose.translation.to_array());
        assert_eq!(t.rot.yaw_pitch().0, 31.5);
        assert_eq!(t.scale, 2.);
        assert!(e.palette.is_some());
    }
    assert_eq!(e.history_depth(), (2, 0));
    keys(e, s, &[Escape, KeyU, KeyU])?;
    assert_eq!(s.stage().entities().len(), before);
    down(e, s)?;
    let p = (125..550)
        .map(|y| [70., y as f64])
        .find(
            |p| matches!(e.studio.action(*p),Some(Action::Entity(id)) if Some(*id)==s.id("first")),
        )
        .context("first row must be visible")?;
    drag(e, p);
    assert!(e.pointer_up(s, None)?);
    let entity = &s.stage().entities()[s.row_of(e.selected_id().unwrap()).unwrap()];
    assert_eq!(entity.parent.as_ref().unwrap().0, "first");
    assert_eq!(
        s.typed::<Transform>(e.selected_id().unwrap()).unwrap().at,
        [0.; 3]
    );
    assert_eq!(e.history_depth(), (1, 0));
    Ok(())
}

fn scene_dock(name: &str) -> Result<(Editor, Scene, Camera)> {
    let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let scene = Scene::read(
        &project.scene(name),
        &Registry::core(),
        &Overrides::default(),
    )?;
    let mut e = Editor::default();
    e.toggle(true);
    e.mount(&scene, None)?;
    e.layout_docks(
        vk::Extent2D {
            width: 1760,
            height: 1050,
        },
        1.,
    );
    e.update_scale(1.);
    let start = scene.start();
    let cam = Camera {
        pos: start.at.into(),
        yaw: start.yaw_deg.to_radians(),
        pitch: start.pitch_deg.to_radians(),
        fov_y: start.fov_deg.to_radians(),
    };
    e.paint_docks(&scene, &cam);
    Ok((e, scene, cam))
}

fn actor_dock(name: &str, actor: &str) -> Result<(Editor, Scene, Camera)> {
    let (mut e, mut scene, cam) = scene_dock(name)?;
    ex(&mut e, &mut scene, &format!("select {actor}"))?;
    keys(&mut e, &mut scene, &[F8])?;
    assert!(e.studio.state.timeline.is_some());
    e.paint_docks(&scene, &cam);
    Ok((e, scene, cam))
}

#[test]
fn timeline_keyboard_scrub_duplicate_insert_edit_and_cancel_preserve_actor() -> Result<()> {
    use voxel_scene::{animation::ActorKind, mesh::Meshes};
    let (mut e, mut scene, _) = actor_dock("walker", "worker")?;
    let meshes = Meshes::default();
    let id = e.selected_id().unwrap();
    let read = |s: &Scene| s.timeline(id, ActorKind::Voxel, None, &meshes);
    keys(&mut e, &mut scene, &[Digit3, KeyL])?;
    let t = e.tick_timeline(&scene, &meshes).unwrap().time_s;
    assert!((t - 0.05).abs() < 1e-9);
    assert!(!scene.has_unsaved_changes());
    send(&mut e, &mut scene, KeyD, None, Mods::CONTROL)?;
    enter(&mut e, &mut scene, "reach")?;
    assert_eq!(read(&scene)?.assigned, "reach");
    keys(&mut e, &mut scene, &[KeyJ, KeyT])?;
    enter(&mut e, &mut scene, "0.45")?;
    keys(&mut e, &mut scene, &[KeyI])?;
    let input = e.studio.state.input.as_ref().unwrap();
    assert_eq!(input.line.text, "-0.024 0 0.036  0 0 0");
    assert!(enter(&mut e, &mut scene, "not a key").is_err());
    assert!(e.studio.state.input.is_some());
    keys(&mut e, &mut scene, &[Escape])?;
    assert_eq!(e.history_depth(), (1, 0));
    ex(&mut e, &mut scene, "key 0 0.1 0 0 0 -27")?;
    let clip = read(&scene)?;
    assert_eq!(clip.tracks[0].times, [0., 0.45, 0.5, 1., 1.5]);
    assert_eq!(clip.key_at(0, 0.45)?.offset, [0., 0.1, 0.]);
    keys(&mut e, &mut scene, &[KeyM])?;
    enter(&mut e, &mut scene, "reached")?;
    keys(&mut e, &mut scene, &[KeyI])?;
    enter(&mut e, &mut scene, "reach.end")?;
    ex(&mut e, &mut scene, "duration 4")?;
    let clip = read(&scene)?;
    assert_eq!(clip.markers[1].name, "reach.end");
    assert_eq!(clip.markers[1].t, 0.9);
    assert_eq!(clip.tracks[0].times[1], 0.9);
    let p = e.tick_timeline(&scene, &meshes).unwrap();
    assert_eq!(p.time_s, 0.9);
    keys(&mut e, &mut scene, &[Delete])?;
    assert_eq!(read(&scene)?.markers.len(), 4);
    assert!(keys(&mut e, &mut scene, &[Delete]).is_err());
    assert_eq!(e.selected_id(), Some(id));
    assert!(scene.row_of(id).is_some());
    keys(&mut e, &mut scene, &[KeyU; 6])?;
    assert!(!scene.has_unsaved_changes());
    assert_eq!(e.tick_timeline(&scene, &meshes).unwrap().clip, "march");
    keys(&mut e, &mut scene, &[F8])?;
    assert!(e.tick_timeline(&scene, &meshes).is_none());
    Ok(())
}

#[test]
fn timeline_point_drag_is_one_transaction_and_repaints_just_the_time_axis() -> Result<()> {
    use voxel_scene::{animation::ActorKind, mesh::Meshes};
    let (mut e, mut s, cam) = actor_dock("walker", "worker")?;
    let meshes = Meshes::default();
    let actor = e.selected_id().unwrap();
    let read = |s: &Scene| s.timeline(actor, ActorKind::Voxel, None, &meshes);
    let rect = e.studio.state.layout.assets;
    let x = |t: f64| rect.x as f64 + 196. + t * (rect.w as f64 - 226.) * 0.5;
    let y = rect.y as f64 + 101.;
    for cancel in [true, false] {
        let point = [x(0.5), y];
        e.cursor = Some(point);
        assert!(matches!(
            e.studio.action(point),
            Some(Action::Timeline(timeline::Control::Lane(1)))
        ));
        e.dock_pointer(&mut s, None, Mods::empty())?;
        e.paint_docks(&s, &cam);
        let versions = e.studio.docks.each_ref().map(|d| d.test_version());
        for t in [0.55, 0.6, 0.75] {
            e.dock_motion([x(t), y]);
            e.cursor = Some([x(t), y]);
            e.paint_docks(&s, &cam);
        }
        for (i, dock) in e.studio.docks.iter().enumerate() {
            assert_eq!(
                dock.test_version() - versions[i],
                if i == 4 { 3 } else { 0 }
            );
        }
        assert!(!s.has_unsaved_changes());
        if cancel {
            keys(&mut e, &mut s, &[Escape])?;
            assert!(!e.pointer_up(&mut s, None)?);
            assert_eq!(e.history_depth(), (0, 0));
            assert_eq!(e.tick_timeline(&s, &meshes).unwrap().time_s, 0.5);
        } else {
            assert!(e.pointer_up(&mut s, None)?);
            assert_eq!(e.history_depth(), (1, 0));
            assert_eq!(read(&s)?.tracks[0].times[1], 0.75);
            keys(&mut e, &mut s, &[KeyU])?;
            assert_eq!(read(&s)?.tracks[0].times[1], 0.5);
        }
    }
    Ok(())
}

#[test]
fn timeline_glb_preview_is_transient_and_event_undo_survives_play() -> Result<()> {
    use voxel_scene::animation::ActorKind;
    let (mut e, mut s, _) = actor_dock("courier", "courier")?;
    let meshes = s.meshes()?;
    let id = e.selected_id().unwrap();
    let read = |s: &Scene| s.timeline(id, ActorKind::Mesh, None, &meshes);
    keys(&mut e, &mut s, &[BracketRight, End])?;
    let p = e.tick_timeline(&s, &meshes).unwrap();
    assert_eq!(p.clip, "travel");
    assert!((p.time_s - 1.2).abs() < 1e-5);
    assert_eq!(read(&s)?.name, "stride");
    assert!(!s.has_unsaved_changes());
    keys(&mut e, &mut s, &[Enter, KeyJ])?;
    assert_eq!(read(&s)?.name, "travel");
    assert!(keys(&mut e, &mut s, &[Delete]).is_err());
    ex(&mut e, &mut s, "marker arrived")?;
    assert_eq!(read(&s)?.markers.last().unwrap().name, "arrived");
    e.can_start_play()?;
    e.set_playing(Some(false));
    assert!(e.tick_timeline(&s, &meshes).is_none());
    e.set_playing(None);
    assert_eq!(e.tick_timeline(&s, &meshes).unwrap().clip, "travel");
    keys(&mut e, &mut s, &[KeyU, KeyU])?;
    assert_eq!(e.tick_timeline(&s, &meshes).unwrap().clip, "stride");
    assert!(!s.has_unsaved_changes());
    ex(&mut e, &mut s, "select sun")?;
    assert!(e.tick_timeline(&s, &meshes).is_none());
    Ok(())
}

#[test]
fn file_mesh_on_the_ground_and_an_event_emitter_survive_history_and_reload() -> Result<()> {
    use voxel_scene::{
        audio::{AudioEmitter, Playback},
        mesh::MeshActor,
    };
    let (dir, mut s, mut e, view, cam) = starter("core:flat")?;
    let root = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    for (scene, file, name, filter) in [
        ("audio", "chime.wav", "chime", Filter::Sounds),
        ("courier", "courier.glb", "courier", Filter::Meshes),
    ] {
        keys(&mut e, &mut s, &[KeyI])?;
        let path = root.scene(scene).parent().unwrap().join(file);
        enter(&mut e, &mut s, path.to_str().unwrap())?;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(result) = e.poll_import(&mut s, None) {
                assert!(result?);
                break;
            }
            ensure!(Instant::now() < deadline, "import timed out");
            std::thread::sleep(Duration::from_millis(2));
        }
        let g = &mut e.studio.state.gallery;
        g.update(&s, 1400., 230.);
        assert_eq!(g.get(), Some(&(filter, name.into())));
    }
    ex(&mut e, &mut s, "mesh courier")?;
    keys(&mut e, &mut s, &[KeyL, KeyL])?;
    let media = e.palette.as_ref().unwrap().media.as_ref().unwrap();
    let lower = media.bounds.lo[1];
    assert_eq!(media.setting(), "stride");
    e.update_scale(1.);
    assert_eq!(e.asset_click(&mut s, None, &cam, view)?, Some(true));
    let id = e.selected_id().unwrap();
    let t = s.typed::<Transform>(id).unwrap().clone();
    assert_eq!(s.typed::<MeshActor>(id).unwrap().clip, "stride");
    assert!(
        (t.at[1] + lower).abs() < 1e-5,
        "rest feet should touch Y=0, got {} + {lower}",
        t.at[1]
    );
    let meshes = s.meshes()?;
    keys(&mut e, &mut s, &[F8])?;
    ex(&mut e, &mut s, "time 0.20")?;
    ex(&mut e, &mut s, "marker step")?;
    e.tick_timeline(&s, &meshes).context("preview lost")?;
    keys(&mut e, &mut s, &[KeyC])?;
    enter(&mut e, &mut s, "chime")?;
    assert_eq!(e.selected_id(), Some(id));
    assert_eq!(s.audio().len(), 1);
    let active = |s: &Scene| match s.audio()[0].cue.as_ref() {
        Some(voxel_audio::Cue::Named {
            owner,
            name,
            offset,
        }) => {
            assert_eq!(*owner, id.0);
            assert_eq!(&**name, "step");
            assert_eq!(*offset, glam::DVec3::ZERO);
        }
        _ => panic!("missing named cue"),
    };
    active(&s);
    keys(&mut e, &mut s, &[KeyU])?;
    assert!(s.audio().is_empty());
    send(&mut e, &mut s, KeyR, None, Mods::CONTROL)?;
    active(&s);
    keys(&mut e, &mut s, &[F8])?;
    ex(&mut e, &mut s, "sound chime")?;
    keys(&mut e, &mut s, &[KeyL])?;
    e.update_scale(1.);
    assert_eq!(e.asset_click(&mut s, None, &cam, view)?, Some(true));
    let sound = e.selected_id().unwrap();
    assert_eq!(
        s.typed::<AudioEmitter>(sound).unwrap().playback,
        Playback::Loop
    );
    s.save()?;
    let path = Project::find(&dir)?.scene("start");
    let reopened = Scene::read(&path, &Registry::core(), &Overrides::default())?;
    assert_eq!(reopened.audio().len(), 2);
    assert!(reopened.audio().iter().any(|x| x.looping));
    assert!(reopened.audio().iter().any(|x| x.cue.is_some()));
    assert_eq!(reopened.typed::<MeshActor>(id).unwrap().clip, "stride");
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn component_builder_presents_scene_assets_and_clip_dropdown_without_writing_raw_fields(
) -> Result<()> {
    use voxel_scene::mesh::MeshActor;
    let (mut e, mut s, cam) = actor_dock("courier", "courier")?;
    keys(&mut e, &mut s, &[F8])?;
    ex(&mut e, &mut s, "new empty CourierTwo")?;
    let id = e.selected_id().unwrap();
    ex(&mut e, &mut s, "add MeshActor")?;
    assert_eq!(
        e.studio.state.input.as_ref().unwrap().line.text,
        "add MeshActor "
    );
    e.paint_docks(&s, &cam);
    keys(&mut e, &mut s, &[Tab, Enter])?;
    let actor = |scene: &Scene| scene.typed::<MeshActor>(id).map(|v| v.clone());
    assert_eq!(actor(&s).unwrap().clip, "");
    e.paint_docks(&s, &cam);
    let field = (0..64)
        .find(|i| {
            e.studio
                .state
                .inspector
                .get(*i)
                .is_some_and(|v| v.label == "clip")
        })
        .unwrap();
    let meshes = s.meshes()?;
    e.control_with(&mut s, Some(&meshes), controls::Control::Open(field))?;
    keys(&mut e, &mut s, &[Slash])?;
    send(&mut e, &mut s, KeyI, Some("impossible"), Mods::empty())?;
    keys(&mut e, &mut s, &[ArrowDown, PageDown, ArrowUp])?;
    e.paint_docks(&s, &cam);
    assert!(keys(&mut e, &mut s, &[Enter]).is_err());
    assert!(e.studio.state.control.is_some());
    assert_eq!(actor(&s).unwrap().clip, "");
    send(&mut e, &mut s, KeyA, None, Mods::CONTROL)?;
    send(&mut e, &mut s, KeyT, Some("TRA vel"), Mods::empty())?;
    keys(&mut e, &mut s, &[Enter])?;
    assert_eq!(actor(&s).unwrap().clip, "travel");
    keys(&mut e, &mut s, &[KeyU])?;
    assert_eq!(actor(&s).unwrap().clip, "");
    keys(&mut e, &mut s, &[KeyU])?;
    assert!(actor(&s).is_none());
    send(&mut e, &mut s, KeyR, None, Mods::CONTROL)?;
    assert!(actor(&s).is_some());
    Ok(())
}

#[test]
fn author_a_formation_from_an_existing_rig_edit_two_axis_controls_and_undo() -> Result<()> {
    use voxel_scene::crowd::Formation;
    let (mut e, mut s, cam) = actor_dock("walker", "worker")?;
    keys(&mut e, &mut s, &[F8])?;
    ex(&mut e, &mut s, "new empty Caravan")?;
    let id = e.selected_id().unwrap();
    ex(&mut e, &mut s, "add Formation worker")?;
    e.paint_docks(&s, &cam);
    let field = |e: &Editor, label: &str| {
        (0..64)
            .find(|i| {
                e.studio
                    .state
                    .inspector
                    .get(*i)
                    .is_some_and(|v| v.label == label)
            })
            .unwrap()
    };
    let first = field(&e, "size.X");
    assert_eq!(field(&e, "size.Z"), first + 1);
    e.control(&mut s, controls::Control::Adjust(first, 3))?;
    assert_eq!(s.typed::<Formation>(id).unwrap().size, [7, 4]);
    assert_eq!(s.crowd()?.len(), 28);
    e.paint_docks(&s, &cam);
    let spacing = field(&e, "spacing_m.Z");
    e.control(&mut s, controls::Control::Adjust(spacing, 2))?;
    assert_eq!(s.typed::<Formation>(id).unwrap().spacing_m, [1.8, 1.75]);
    keys(&mut e, &mut s, &[KeyU, KeyU])?;
    assert_eq!(s.typed::<Formation>(id).unwrap().size, [4, 4]);
    assert_eq!(s.typed::<Formation>(id).unwrap().spacing_m, [1.8, 1.5]);
    keys(&mut e, &mut s, &[KeyU])?;
    assert!(s.typed::<Formation>(id).is_none());
    Ok(())
}

#[test]
fn place_an_animated_character_or_grounded_company_from_one_asset() -> Result<()> {
    use voxel_scene::{animation::Animated, crowd::Formation};
    let (mut e, mut s, mut cam) = actor_dock("walker", "worker")?;
    cam.pos = [44., 18., 47.].into();
    cam.pitch = -0.52;
    let view = e.viewport(
        1760,
        1050,
        vk::Extent2D {
            width: 1760,
            height: 1050,
        },
    );
    keys(&mut e, &mut s, &[F8, KeyA, Slash])?;
    enter(&mut e, &mut s, "worker")?;
    assert_eq!(e.studio.state.gallery.get().unwrap().0, Filter::Rigs);
    keys(&mut e, &mut s, &[Enter])?;
    e.cursor = Some([800., 550.]);
    e.update_scale(1.);
    e.update_asset_preview(&s, None, &cam, view)?;
    assert_eq!(e.palette.as_ref().unwrap().bounds().unwrap().lo[1], 8.);
    assert!(e.placement_ghost(&s, cam.pos).is_some());
    assert_eq!(e.asset_click(&mut s, None, &cam, view)?, Some(true));
    let first = e.selected_id().unwrap();
    assert_eq!(s.typed::<Animated>(first).unwrap().clip, "march");
    assert_eq!(s.typed::<Transform>(first).unwrap().at[1], 8.);
    keys(&mut e, &mut s, &[KeyU])?;
    assert!(s.row_of(first).is_none());
    ex(&mut e, &mut s, "rig worker")?;
    keys(&mut e, &mut s, &[KeyG, KeyR, KeyH, KeyH])?;
    e.update_scale(1.);
    e.update_asset_preview(&s, None, &cam, view)?;
    assert!(e.placement_ghost(&s, cam.pos).is_some());
    let group = e.palette.as_ref().unwrap().bounds().unwrap();
    assert!(group.hi[0] - group.lo[0] > 4.5 && group.hi[2] - group.lo[2] > 5.4);
    assert_eq!(e.asset_click(&mut s, None, &cam, view)?, Some(true));
    let second = e.selected_id().unwrap();
    assert!(s.typed::<Formation>(second).unwrap().grounded);
    assert_eq!(s.typed::<Transform>(second).unwrap().at[1], 8.);
    assert_eq!(s.crowd()?.len(), 16);
    keys(&mut e, &mut s, &[KeyU])?;
    assert!(s.crowd()?.is_empty());
    ex(&mut e, &mut s, "formation worker")?;
    keys(&mut e, &mut s, &[Escape])?;
    assert!(s.stack().dirty().is_empty());
    Ok(())
}

#[test]
fn drawing_editing_and_reordering_a_rotated_grounded_route_is_one_scene_change() -> Result<()> {
    use voxel_scene::crowd::Formation;
    let (mut e, mut s, mut cam) = actor_dock("walker", "worker")?;
    cam.pos = [45., 27., 50.].into();
    cam.pitch = -42_f32.to_radians();
    let view = e.viewport(
        1760,
        1050,
        vk::Extent2D {
            width: 1760,
            height: 1050,
        },
    );
    ex(&mut e, &mut s, "formation worker")?;
    keys(&mut e, &mut s, &[KeyR])?;
    e.cursor = Some([1130., 530.]);
    e.update_scale(1.);
    assert_eq!(e.asset_click(&mut s, None, &cam, view)?, Some(true));
    let id = e.selected_id().unwrap();
    let root = s.stage().placed(s.row_of(id).unwrap());
    let before = s.inspection_revision();
    e.paint_docks(&s, &cam);
    ex(&mut e, &mut s, "patrol")?;
    assert!(e.can_start_play().is_err());
    e.paint_docks(&s, &cam);
    let press = |e: &mut Editor, s: &mut Scene, p, mods| -> Result<()> {
        e.cursor = Some(p);
        assert_eq!(e.dock_pointer(s, None, mods)?, Some(Request::Handled));
        Ok(())
    };
    let p = [620., 517.];
    press(&mut e, &mut s, p, Mods::empty())?;
    e.pointer_up(&mut s, None)?;
    press(&mut e, &mut s, [550., 254.], Mods::empty())?;
    e.pointer_up(&mut s, None)?;
    press(&mut e, &mut s, p, Mods::empty())?;
    e.cursor = Some([671., 638.]);
    e.patrol_motion(&s, None, &cam)?;
    e.pointer_up(&mut s, None)?;
    keys(&mut e, &mut s, &[KeyU])?;
    // Inserting between the two existing points and moving it down must
    // preserve their coordinates, even in a rotated formation.
    keys(&mut e, &mut s, &[Home])?;
    press(&mut e, &mut s, [978., 227.], Mods::SHIFT)?;
    e.pointer_up(&mut s, None)?;
    send(&mut e, &mut s, KeyJ, None, Mods::SHIFT)?;
    keys(&mut e, &mut s, &[KeyI])?;
    assert!(enter(&mut e, &mut s, "bad coordinate").is_err());
    send(&mut e, &mut s, KeyA, None, Mods::CONTROL)?;
    enter(&mut e, &mut s, "3.25 -2")?;
    keys(&mut e, &mut s, &[KeyA])?;
    enter(&mut e, &mut s, "4 1")?;
    keys(&mut e, &mut s, &[Delete, KeyU])?;
    send(&mut e, &mut s, KeyR, None, Mods::CONTROL)?;
    assert_eq!(before, s.inspection_revision());
    keys(&mut e, &mut s, &[Enter])?;
    assert!(e.studio.state.route.is_none());
    let route = s.typed::<Formation>(id).unwrap().patrol.clone();
    assert_eq!(route.len(), 3);
    assert_eq!(route[2], [3.25, 0., -2.]);
    let target =
        glam::DVec3::from(root.at) + root.rot.as_dquat().normalize() * glam::DVec3::from(route[0]);
    let v = e.studio.state.layout.viewport;
    let screen = voxel_engine::overlay::OverlayView::new(&cam, [v.w, v.h])
        .project(target)
        .unwrap();
    assert!((screen.x + v.x as f32 - p[0] as f32).abs() < 3.);
    assert!((screen.y + v.y as f32 - p[1] as f32).abs() < 3.);
    assert_eq!(s.crowd()?.len(), 16);
    keys(&mut e, &mut s, &[KeyU])?;
    assert!(s.typed::<Formation>(id).unwrap().patrol.is_empty());
    send(&mut e, &mut s, KeyR, None, Mods::CONTROL)?;
    assert_eq!(s.typed::<Formation>(id).unwrap().patrol, route);
    ex(&mut e, &mut s, "patrol")?;
    keys(&mut e, &mut s, &[Delete, Escape])?;
    assert_eq!(s.typed::<Formation>(id).unwrap().patrol, route);
    Ok(())
}

#[test]
fn pilot_capture_and_cut_move_the_play_view_with_one_inverse() -> Result<()> {
    let p = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let mut s = Scene::read(
        &p.scene("waystation"),
        &Registry::core(),
        &Overrides::default(),
    )?;
    let mut e = Editor::default();
    e.toggle(true);
    e.mount(&s, None)?;
    e.layout_docks(
        vk::Extent2D {
            width: 1760,
            height: 1050,
        },
        1.,
    );
    let start = *s.start();
    let old = s.start_view_id()?;
    let mut camera = Camera {
        pos: start.at.into(),
        yaw: 1.,
        pitch: 0.,
        fov_y: 58f32.to_radians(),
    };
    e.studio.state.camera = Some(camera);
    ex(&mut e, &mut s, "new camera Terrace")?;
    let id = e.selected_id().unwrap();
    assert_ne!(id, old);
    assert_eq!(s.start_view_id()?, old);
    camera.pos.y += 3.25;
    camera.pitch = -0.7;
    e.studio.state.camera = Some(camera);
    ex(&mut e, &mut s, "shot")?;
    assert_eq!(s.start_view_id()?, id);
    let new = *s.start();
    assert_eq!(new.at, camera.pos.to_array());
    ex(&mut e, &mut s, "undo")?;
    assert_eq!(s.start_view_id()?, old);
    assert_eq!(s.typed::<Transform>(id).unwrap().at, start.at);
    ex(&mut e, &mut s, "redo")?;
    assert_eq!(*s.start(), new);
    ex(&mut e, &mut s, "pilot view")?;
    assert_eq!(e.preview_view(), Some(old));
    keys(&mut e, &mut s, &[KeyV])?;
    assert_eq!(e.preview_view(), None);
    ex(&mut e, &mut s, "pilot Terrace")?;
    assert_eq!(e.preview_view(), Some(id));
    ex(&mut e, &mut s, "pilot")?;
    assert_eq!(e.preview_view(), None);
    ex(&mut e, &mut s, "select view")?;
    send(&mut e, &mut s, KeyF, None, Mods::CONTROL | Mods::SHIFT)?;
    assert_eq!(s.typed::<Transform>(old).unwrap().at, new.at);
    assert_eq!(s.start_view_id()?, id);
    ex(&mut e, &mut s, "spawn")?;
    assert_eq!(s.start_view_id()?, old);
    assert_eq!(*s.start(), new);
    assert!(e.ex(&mut s, None, "pilot first").is_err());
    Ok(())
}

#[test]
fn source_picker_filters_and_selects_without_starting_an_import() -> Result<()> {
    use super::super::assets::source::Op;
    fn ready(e: &mut Editor) -> Result<String> {
        let picker = e
            .palette
            .as_mut()
            .and_then(|p| p.import.as_mut())
            .and_then(|ui| ui.picker.as_mut())
            .context("missing picker")?;
        let start = Instant::now();
        while picker.pending() {
            ensure!(start.elapsed() < Duration::from_secs(5), "scan timed out");
            if !picker.poll() {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        assert!(picker.error.is_none(), "{:?}", picker.error);
        Ok(picker.label.clone())
    }
    let p = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let mut s = Scene::read(&p.scene("yard"), &Registry::core(), &Overrides::default())?;
    let mut e = Editor::default();
    e.toggle(true);
    e.mount(&s, None)?;
    e.layout_docks(
        vk::Extent2D {
            width: 1760,
            height: 1050,
        },
        1.,
    );
    ex(&mut e, &mut s, "browse")?;
    // Navigate several times before a single poll. Only the latest
    // requested folder can supply selectable rows.
    keys(&mut e, &mut s, &[KeyP, KeyA, KeyS])?;
    assert_eq!(ready(&mut e)?, "project://assets/scenes");
    keys(&mut e, &mut s, &[Slash])?;
    enter(&mut e, &mut s, "yard mesh")?;
    assert_eq!(ready(&mut e)?, "project://assets/scenes/yard-mesh");
    e.perform(&mut s, None, Action::Source(Op::Select(0)))?;
    assert!(ready(&mut e)?.ends_with("/models"));
    keys(&mut e, &mut s, &[End, Enter])?;
    let import = e.palette.as_ref().unwrap().import.as_ref().unwrap();
    assert!(import.picker.is_none());
    assert!(!import.busy());
    assert_eq!(
        import.path.text,
        "project://assets/scenes/yard-mesh/models/buttress.obj"
    );
    keys(&mut e, &mut s, &[Tab])?;
    assert!(ready(&mut e)?.ends_with("/models"));
    let picker = e
        .palette
        .as_ref()
        .unwrap()
        .import
        .as_ref()
        .unwrap()
        .picker
        .as_ref()
        .unwrap();
    assert_eq!(picker.entry(picker.cursor).unwrap().name, "buttress.obj");
    keys(&mut e, &mut s, &[KeyH])?;
    assert!(ready(&mut e)?.ends_with("/yard-mesh"));
    keys(&mut e, &mut s, &[Escape])?;
    assert!(e.importing());
    keys(&mut e, &mut s, &[Escape])?;
    assert!(!e.importing());
    assert!(!s.has_unsaved_changes());
    Ok(())
}

#[test]
fn tab_cycles_panels_without_starting_play_and_preserves_prompt_completion() -> Result<()> {
    let p = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let mut s = Scene::read(
        &p.scene("waystation"),
        &Registry::core(),
        &Overrides::default(),
    )?;
    let mut e = Editor::default();
    e.toggle(true);
    e.mount(&s, None)?;
    e.focus_dock(Focus::Tree);
    for focus in [
        Focus::Viewport,
        Focus::Inspector,
        Focus::Assets,
        Focus::Tree,
    ] {
        assert_eq!(
            e.dock_key(&mut s, None, Tab, None, Mods::empty(), false)?,
            Some(Request::Handled)
        );
        assert_eq!(e.studio.state.focus, focus);
    }
    send(&mut e, &mut s, Tab, None, Mods::SHIFT)?;
    assert_eq!(e.studio.state.focus, Focus::Assets);
    assert_eq!(
        e.dock_key(&mut s, None, F5, None, Mods::empty(), false)?,
        Some(Request::Play)
    );
    e.set_playing(Some(false));
    e.set_play_capture(true);
    assert!(e.studio.state.play_captured);
    e.set_playing(Some(true));
    assert!(!e.studio.state.play_captured);
    e.set_playing(None);
    assert!(!e.playing());
    Ok(())
}

#[test]
fn layered_files_revert_only_selection_and_keep_undo_bound_to_original_file() -> Result<()> {
    let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let dir = std::env::temp_dir().join(format!("lv-layers-{}", voxel_scene::IdText::mint()));
    let reg = Registry::core();
    project.package(
        &dir,
        &reg,
        &PackageOptions {
            scenes: ["footsteps".into()].into(),
            ..Default::default()
        },
    )?;
    let p = Project::find(&dir)?;
    let file = p.scene("footsteps");
    let open = || Scene::read(&file, &reg, &Overrides::default());
    let mut s = open()?;
    let mut e = Editor::default();
    e.toggle(true);
    e.mount(&s, None)?;
    e.layout_docks(
        vk::Extent2D {
            width: 1760,
            height: 1050,
        },
        1.,
    );
    let name = |s: &Scene, id: &str| {
        s.stage().entities()[s.stage().row(id).unwrap()]
            .name
            .clone()
    };
    let root = s.stack().target();
    let base = s.stage().defining_layer(s.stage().row("courier").unwrap());
    assert!(base < root);
    let original = std::fs::read(&file)?;
    for cmd in [
        "select courier",
        "rename Lead",
        "select view",
        "rename Scout",
        "move 1 0 0",
    ] {
        ex(&mut e, &mut s, cmd)?;
    }
    let before = s.stack().layers()[root].over.entities.clone();
    assert_eq!(before.len(), 2);
    ex(&mut e, &mut s, "revert")?;
    assert_eq!(name(&s, "courier"), "Lead");
    assert_eq!(name(&s, "view"), "");
    ex(&mut e, &mut s, "layer source")?;
    assert_eq!(s.stack().target(), base);
    keys(&mut e, &mut s, &[KeyU])?;
    assert_eq!(s.stack().layers()[root].over.entities, before);
    assert_eq!(s.stack().dirty(), [root]);
    send(&mut e, &mut s, KeyR, None, Mods::CONTROL)?;
    let bad = voxel_scene::Change::Rename {
        id: voxel_scene::IdText("boot.left".into()),
        name: "Later".into(),
    };
    assert!(s
        .apply(voxel_scene::Change::Group(vec![
            voxel_scene::Change::Rename {
                id: voxel_scene::IdText("view".into()),
                name: "Earlier".into()
            },
            bad,
        ]))
        .is_err());
    assert_eq!(name(&s, "view"), "");
    assert_eq!(s.stack().dirty(), [root]);
    ex(&mut e, &mut s, "rename Survey")?;
    assert_eq!(s.stack().dirty(), [base, root]);
    ex(&mut e, &mut s, "wlayer")?;
    assert_eq!(std::fs::read(&file)?, original);
    assert_eq!(s.stack().dirty(), [root]);
    let intermediate = open()?;
    assert_eq!(name(&intermediate, "view"), "Survey");
    assert_eq!(name(&intermediate, "courier"), "");
    ex(&mut e, &mut s, "layer root")?;
    assert_eq!(s.stack().target(), root);
    send(&mut e, &mut s, KeyS, None, Mods::CONTROL)?;
    let saved = open()?;
    assert_eq!(name(&saved, "view"), "Survey");
    assert_eq!(name(&saved, "courier"), "Lead");
    keys(&mut e, &mut s, &[KeyU])?;
    assert_eq!(s.stack().dirty(), [base]);
    assert_eq!(name(&s, "view"), "");
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn select_voxel_corners_rotate_cut_paste_export_and_cancel_on_a_stale_read() -> Result<()> {
    use voxel_engine::edit::Shape;
    use voxel_scene::Change;
    let p = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let dir = std::env::temp_dir().join(format!("lv-region-{}", voxel_scene::IdText::mint()));
    let reg = Registry::core();
    p.package(
        &dir,
        &reg,
        &PackageOptions {
            scenes: ["waystation".into()].into(),
            ..Default::default()
        },
    )?;
    let file = Project::find(&dir)?.scene("waystation");
    let open = || Scene::read(&file, &reg, &Overrides::default());
    let mut s = open()?;
    let mut e = Editor::default();
    e.toggle(true);
    e.mount(&s, None)?;
    let size = vk::Extent2D {
        width: 1760,
        height: 1050,
    };
    e.layout_docks(size, 1.);
    let view = e.viewport(1760, 1050, size);
    let cam = Camera {
        pos: [12.03125, 12., 14.03125].into(),
        yaw: 0.,
        pitch: -std::f32::consts::FRAC_PI_2,
        fov_y: 60f32.to_radians(),
    };
    let middle = [
        view.offset.x as f64 + view.extent.width as f64 * 0.5,
        view.offset.y as f64 + view.extent.height as f64 * 0.5,
    ];
    let click = |e: &mut Editor, s: &mut Scene, point| -> Result<bool> {
        e.move_pointer(point);
        e.update_scale(1.);
        e.brush_click(s, None, &cam, view)?
            .context("region not active")
    };
    let finish = |e: &mut Editor, s: &mut Scene| -> Result<bool> {
        let limit = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(out) = e.poll_region(s) {
                let changed = out?;
                if e.brush
                    .as_ref()
                    .and_then(|b| b.region.as_ref())
                    .is_none_or(|r| !r.pending())
                {
                    return Ok(changed);
                }
            }
            ensure!(Instant::now() < limit, "Region job didn't finish");
            std::thread::yield_now();
        }
    };
    send(&mut e, &mut s, KeyB, None, Mods::SHIFT)?;
    assert!(!click(&mut e, &mut s, middle)?);
    assert!(!click(&mut e, &mut s, [middle[0] + 112., middle[1] + 80.])?);
    let mark = e
        .brush
        .as_ref()
        .unwrap()
        .region
        .as_ref()
        .unwrap()
        .selected()
        .unwrap();
    assert_eq!((mark.0[1], mark.1[1]), (127, 127));
    assert!(mark.1[0] > mark.0[0] && mark.1[2] > mark.0[2]);
    keys(&mut e, &mut s, &[KeyY])?;
    assert!(!finish(&mut e, &mut s)?);
    assert!(!s.has_unsaved_changes());
    let [w, h, d] = e.voxel_clipboard.as_ref().unwrap().size();
    keys(&mut e, &mut s, &[KeyR])?;
    assert_eq!(e.voxel_clipboard.as_ref().unwrap().size(), [d, h, w]);
    assert!(click(&mut e, &mut s, middle)?);
    let point = [192, 128, 224];
    assert_eq!(s.voxels()?.voxel(point), s.material("pavers").unwrap());
    keys(&mut e, &mut s, &[KeyU])?;
    assert_eq!(s.voxels()?.voxel(point), 0);
    ex(&mut e, &mut s, "cut 193 127 224 192 127 224")?;
    let late = Change::Voxels {
        layer: "edits".into(),
        brush: Shape::Box {
            lo: point,
            hi: point,
        },
        material: "gold".into(),
    };
    let inverse = s.apply(late)?;
    assert!(finish(&mut e, &mut s).is_err());
    assert_eq!(s.voxels()?.voxel(point), s.material("gold").unwrap());
    assert_ne!(s.voxels()?.voxel([192, 127, 224]), 0);
    s.apply(inverse)?;
    ex(&mut e, &mut s, "cut 193 127 224 192 127 224")?;
    assert!(finish(&mut e, &mut s)?);
    assert_eq!(s.voxels()?.voxel([192, 127, 224]), 0);
    keys(&mut e, &mut s, &[KeyU, Escape])?;
    assert!(!s.has_unsaved_changes());
    ex(&mut e, &mut s, "paste 192 128 224")?;
    assert_ne!(s.voxels()?.voxel(point), 0);
    ex(&mut e, &mut s, "extract Tile")?;
    assert!(finish(&mut e, &mut s)?);
    assert_eq!(s.bake_model("Tile")?.grid().size, [2, 1, 1]);
    assert_eq!(e.studio.state.focus, Focus::Assets);
    send(&mut e, &mut s, KeyS, None, Mods::CONTROL)?;
    let saved = open()?;
    assert_eq!(
        saved.bake_model("Tile")?.voxels(),
        &[s.material("pavers").unwrap(); 2]
    );
    assert_ne!(saved.voxels()?.voxel(point), 0);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn override_dock_follows_members_and_one_undo_covers_each_prefab_operation() -> Result<()> {
    let p = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let dir = std::env::temp_dir().join(format!("lv-prefab-dock-{}", voxel_scene::IdText::mint()));
    let reg = Registry::core();
    p.package(
        &dir,
        &reg,
        &PackageOptions {
            scenes: ["waystation".into()].into(),
            ..Default::default()
        },
    )?;
    let file = Project::find(&dir)?.scene("waystation");
    let open = || Scene::read(&file, &reg, &Default::default());
    let mut s = open()?;
    let mut e = Editor::default();
    e.toggle(true);
    e.mount(&s, None)?;
    e.layout_docks(
        vk::Extent2D {
            width: 1760,
            height: 1050,
        },
        1.,
    );
    ex(&mut e, &mut s, "select first")?;
    ex(&mut e, &mut s, "overrides")?;
    let first = s.id("first").unwrap();
    let light = s.id("first/lamp/light").unwrap();
    keys(&mut e, &mut s, &[Digit2, KeyJ, Enter])?;
    assert_eq!(e.selected_id(), Some(light));
    assert!(e.studio.state.focus == Focus::Assets);
    keys(&mut e, &mut s, &[Delete])?;
    assert_eq!(s.template_diff(light)?.changes.len(), 1);
    assert_eq!(
        s.typed::<voxel_scene::effects::Light>(light)
            .unwrap()
            .intensity,
        13.
    );
    keys(&mut e, &mut s, &[KeyU])?;
    assert_eq!(s.template_diff(light)?.changes.len(), 2);
    assert!(s.stack().dirty().is_empty());
    keys(&mut e, &mut s, &[KeyV])?;
    enter(&mut e, &mut s, "welcome")?;
    assert!(e.studio.state.detail.is_none());
    assert_eq!(
        e.studio.state.gallery.get(),
        Some(&(gallery::Filter::Prefabs, "welcome".to_owned()))
    );
    assert_eq!(s.template_diff(first)?.template, "welcome");
    keys(&mut e, &mut s, &[KeyU])?;
    assert_eq!(s.template_diff(first)?.template, "gate");
    send(&mut e, &mut s, KeyR, None, Mods::CONTROL)?;
    assert_eq!(s.template_diff(first)?.template, "welcome");
    ex(&mut e, &mut s, "select third/lamp/glass")?;
    ex(&mut e, &mut s, "rename Amber")?;
    ex(&mut e, &mut s, "overrides")?;
    keys(&mut e, &mut s, &[KeyA])?;
    assert_eq!(s.stage().entity("first/lamp/glass").unwrap().name, "Amber");
    assert!(s.template_diff(s.id("third").unwrap())?.changes.is_empty());
    keys(&mut e, &mut s, &[KeyU])?;
    assert_ne!(s.stage().entity("first/lamp/glass").unwrap().name, "Amber");
    assert_eq!(s.stage().entity("third/lamp/glass").unwrap().name, "Amber");
    ex(&mut e, &mut s, "redo")?;
    s.save()?;
    let copy = open()?;
    assert_eq!(copy.stage().entities(), s.stage().entities());
    ex(&mut e, &mut s, "select sun")?;
    e.studio.state.update(&s, e.selected_id(), e.group.ids());
    assert!(e.studio.state.detail.is_none());
    assert!(s.id("third/lamp/glass").is_some());
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn reference_drill_down_matches_active_edits_and_guards_other_scene_opens() -> Result<()> {
    fn finish(e: &mut Editor) -> Result<()> {
        let until = Instant::now() + Duration::from_secs(10);
        while !e
            .studio
            .state
            .references_mut()
            .context("references closed")?
            .poll()
        {
            ensure!(Instant::now() < until, "asset search timed out");
            std::thread::sleep(Duration::from_millis(2));
        }
        Ok(())
    }
    let p = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let dir = std::env::temp_dir().join(format!("lv-refs-{}", voxel_scene::IdText::mint()));
    let reg = Registry::core();
    p.package(
        &dir,
        &reg,
        &PackageOptions {
            scenes: ["waystation".into(), "yard-mesh".into()].into(),
            sources: true,
            ..Default::default()
        },
    )?;
    let file = Project::find(&dir)?.scene("waystation");
    let mut s = Scene::read(&file, &reg, &Default::default())?;
    let mut e = Editor::default();
    e.toggle(true);
    e.mount(&s, None)?;
    e.layout_docks(
        vk::Extent2D {
            width: 1760,
            height: 1050,
        },
        1.,
    );
    let start = s.start();
    e.paint_docks(
        &s,
        &Camera {
            pos: start.at.into(),
            yaw: start.yaw_deg.to_radians(),
            pitch: start.pitch_deg.to_radians(),
            fov_y: start.fov_deg.to_radians(),
        },
    );
    ex(&mut e, &mut s, "uses template lantern")?;
    finish(&mut e)?;
    keys(&mut e, &mut s, &[Enter])?;
    assert_eq!(e.selected_id(), s.id("first/lamp"));
    keys(&mut e, &mut s, &[Slash])?;
    enter(&mut e, &mut s, "direct")?;
    send(&mut e, &mut s, KeyA, None, Mods::CONTROL)?;
    assert_eq!(e.group.len(), 3);
    keys(&mut e, &mut s, &[Escape])?;
    assert_eq!(e.studio.state.references().unwrap().search(), "");
    send(&mut e, &mut s, KeyA, None, Mods::CONTROL)?;
    assert_eq!(e.group.len(), 6);
    // A now-stale snapshot must not select the object at an old row.
    ex(&mut e, &mut s, "new light")?;
    assert!(s.has_unsaved_changes());
    send(&mut e, &mut s, Digit4, None, Mods::CONTROL)?;
    assert!(keys(&mut e, &mut s, &[Enter]).is_err());
    keys(&mut e, &mut s, &[KeyR])?;
    finish(&mut e)?;
    keys(&mut e, &mut s, &[Enter])?;
    assert_eq!(e.selected_id(), s.id("first/lamp"));

    keys(&mut e, &mut s, &[KeyI])?;
    finish(&mut e)?;
    keys(&mut e, &mut s, &[Slash])?;
    enter(&mut e, &mut s, "BUTTRESS.mtl")?;
    keys(&mut e, &mut s, &[Enter])?;
    finish(&mut e)?;
    keys(&mut e, &mut s, &[KeyH])?;
    finish(&mut e)?;
    assert_eq!(
        e.studio.state.references().unwrap().search(),
        "BUTTRESS.mtl"
    );
    keys(&mut e, &mut s, &[KeyL])?;
    finish(&mut e)?;
    keys(&mut e, &mut s, &[Enter])?;
    assert!(e.studio.state.files.is_some());
    keys(&mut e, &mut s, &[Escape])?;
    assert!(e.studio.state.files.is_none());
    assert!(s.has_unsaved_changes());
    assert_eq!(s.root_file(), file);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn package_dock_checks_the_selected_scenes_and_preserves_existing_output() -> Result<()> {
    fn finish(e: &mut Editor) -> Result<()> {
        let until = Instant::now() + Duration::from_secs(10);
        let panel = e.studio.state.package_mut()?;
        while panel.busy() {
            ensure!(Instant::now() < until, "build timed out");
            panel.poll();
            std::thread::yield_now();
        }
        Ok(())
    }
    let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let temp =
        std::env::temp_dir().join(format!("lv-package-dock-{}", voxel_scene::IdText::mint()));
    let reg = Registry::core();
    project.package(
        &temp,
        &reg,
        &PackageOptions {
            scenes: ["waystation".into(), "yard".into()].into(),
            sources: true,
            ..Default::default()
        },
    )?;
    let p = Project::find(&temp)?;
    let mut s = Scene::read(&p.scene("waystation"), &reg, &Overrides::default())?;
    let mut e = Editor::default();
    e.toggle(true);
    e.mount(&s, None)?;
    e.layout_docks(
        vk::Extent2D {
            width: 1760,
            height: 1050,
        },
        1.,
    );
    ex(&mut e, &mut s, "package builds/demo")?;
    keys(&mut e, &mut s, &[KeyJ, Space, Enter, KeyP, KeyS])?;
    let out = temp.join("builds/demo");
    // Never package a preview with pending edits.
    let inverse = s.apply(voxel_scene::Change::Add(voxel_scene::file::Record::new(
        "work", "pending",
    )))?;
    send(&mut e, &mut s, Enter, None, Mods::CONTROL)?;
    assert!(!e.studio.state.package_mut()?.busy() && !out.exists());
    s.apply(inverse)?;
    send(&mut e, &mut s, KeyS, None, Mods::CONTROL)?;
    send(&mut e, &mut s, Enter, None, Mods::CONTROL)?;
    keys(&mut e, &mut s, &[Escape])?;
    assert!(!e.studio.state.package_open());
    finish(&mut e)?;
    let manifest = voxel_scene::package::Manifest::verify(&out, &reg)?;
    assert_eq!(manifest.scenes.len(), 2);
    assert_eq!(manifest.entry, "yard");
    assert!(manifest.sources && manifest.player.is_none());
    ex(&mut e, &mut s, "package")?;
    send(&mut e, &mut s, Enter, None, Mods::CONTROL)?;
    assert!(!e.studio.state.package_mut()?.busy());
    keys(&mut e, &mut s, &[KeyV])?;
    finish(&mut e)?;
    assert_eq!(
        manifest,
        voxel_scene::package::Manifest::verify(&out, &reg)?
    );
    keys(&mut e, &mut s, &[KeyO])?;
    enter(&mut e, &mut s, "builds/one")?;
    keys(&mut e, &mut s, &[KeyA])?;
    send(&mut e, &mut s, Enter, None, Mods::CONTROL)?;
    finish(&mut e)?;
    let one = voxel_scene::package::Manifest::verify(&temp.join("builds/one"), &reg)?;
    assert_eq!(one.scenes, ["yard".to_string()].into());
    std::fs::remove_dir_all(temp)?;
    Ok(())
}

#[test]
fn console_filter_profiler_and_play_shortcuts_share_the_dock_without_editing() -> Result<()> {
    let (dir, mut s, mut e, _, cam) = starter("core:flat")?;
    let id = e.selected_id();
    send(&mut e, &mut s, Digit5, None, Mods::CONTROL)?;
    assert!(e.studio.state.monitor().unwrap().mode == diagnostics::Mode::Console);
    keys(&mut e, &mut s, &[Slash])?;
    enter(&mut e, &mut s, "world")?;
    assert_eq!(e.studio.state.monitor().unwrap().log.query, "world");
    keys(&mut e, &mut s, &[Slash])?;
    send(&mut e, &mut s, KeyX, Some("other"), Mods::empty())?;
    keys(&mut e, &mut s, &[Escape])?;
    assert_eq!(e.studio.state.monitor().unwrap().log.query, "world");
    send(&mut e, &mut s, Digit6, None, Mods::CONTROL)?;
    assert!(e.studio.state.monitor().unwrap().mode == diagnostics::Mode::Profile);
    e.set_playing(Some(false));
    e.paint_docks(&s, &cam);
    e.set_play_capture(true);
    assert!(e
        .dock_key(&mut s, None, Digit5, None, Mods::CONTROL, false)?
        .is_none());
    e.set_play_capture(false);
    send(&mut e, &mut s, Digit5, None, Mods::CONTROL)?;
    e.paint_docks(&s, &cam);
    keys(&mut e, &mut s, &[Slash])?;
    enter(&mut e, &mut s, "tick")?;
    assert_eq!(e.studio.state.monitor().unwrap().log.query, "tick");
    assert_eq!(
        e.dock_key(&mut s, None, F6, None, Mods::empty(), false)?,
        Some(Request::Pause)
    );
    e.set_playing(None);
    keys(&mut e, &mut s, &[Escape])?;
    assert!(e.studio.state.detail.is_none());
    ex(&mut e, &mut s, "messages map")?;
    assert_eq!(e.studio.state.monitor().unwrap().log.query, "map");
    send(&mut e, &mut s, Digit4, None, Mods::CONTROL)?;
    assert!(e.studio.state.detail.is_none());
    assert_eq!(id, e.selected_id());
    assert!(s.stack().dirty().is_empty());
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn inspector_search_looks_inside_folds_and_addresses_the_matching_axis() -> Result<()> {
    use voxel_scene::crowd::Formation;
    let (mut e, mut s, cam) = actor_dock("walker", "worker")?;
    keys(&mut e, &mut s, &[F8])?;
    ex(&mut e, &mut s, "new empty Caravan")?;
    let id = e.selected_id().unwrap();
    ex(&mut e, &mut s, "add Formation worker")?;
    e.paint_docks(&s, &cam);
    send(&mut e, &mut s, Digit3, None, Mods::CONTROL)?;
    let ins = &mut e.studio.state.inspector;
    ins.toggle(2); // Fold Transform.
    keys(&mut e, &mut s, &[Slash])?;
    enter(&mut e, &mut s, "rotation")?;
    e.paint_docks(&s, &cam);
    assert_eq!(e.studio.state.inspector.get(0).unwrap().label, "Yaw");
    assert!(e.studio.state.inspector.get(3).is_none());
    keys(&mut e, &mut s, &[Escape])?;
    e.paint_docks(&s, &cam);
    assert_eq!(e.studio.state.inspector.get(2).unwrap().label, "rig");
    send(&mut e, &mut s, KeyF, None, Mods::CONTROL)?;
    enter(&mut e, &mut s, "Form size")?;
    e.paint_docks(&s, &cam);
    let ins = &e.studio.state.inspector;
    assert_eq!(ins.get(0).unwrap().label, "size.X");
    assert_eq!(ins.get(1).unwrap().label, "size.Z");
    assert!(ins.get(2).is_none());
    keys(&mut e, &mut s, &[KeyJ, KeyI])?;
    enter(&mut e, &mut s, "13")?;
    assert_eq!(s.typed::<Formation>(id).unwrap().size, [4, 13]);
    keys(&mut e, &mut s, &[Slash])?;
    send(&mut e, &mut s, KeyX, Some("nothing matches"), Mods::empty())?;
    e.paint_docks(&s, &cam);
    assert!(e.studio.state.inspector.get(0).is_none());
    keys(&mut e, &mut s, &[Escape])?;
    e.paint_docks(&s, &cam);
    assert_eq!(e.studio.state.inspector.get(1).unwrap().text, "13");
    keys(&mut e, &mut s, &[KeyJ, Escape])?;
    e.paint_docks(&s, &cam);
    let ins = &e.studio.state.inspector;
    assert_eq!(ins.get(ins.cursor).unwrap().label, "size.Z");
    send(&mut e, &mut s, KeyZ, None, Mods::CONTROL)?;
    assert_eq!(s.typed::<Formation>(id).unwrap().size, [4, 4]);
    Ok(())
}

#[test]
fn shared_inspector_offsets_each_pose_and_sets_absolute_values_in_one_undo() -> Result<()> {
    let (mut e, mut s, cam) = scene_dock("waystation")?;
    let ids = ["first", "second", "third"].map(|name| s.id(name).unwrap());
    let poses = |s: &Scene| ids.map(|id| s.typed::<Transform>(id).unwrap().clone());
    let original = poses(&s);
    e.select_ids(&s, None, ids.to_vec())?;
    send(&mut e, &mut s, Digit3, None, Mods::CONTROL)?;
    assert!(!e.studio.state.inspector.shared());
    send(&mut e, &mut s, KeyA, None, Mods::SHIFT)?;
    e.paint_docks(&s, &cam);
    let ins = &e.studio.state.inspector;
    assert!(ins.shared());
    assert_eq!(ins.get(0).unwrap().range(), Some([26., 38.125]));
    assert!(ins.get(3).unwrap().mixed());
    assert!(!ins.get(6).unwrap().mixed());
    assert!(ins.get(7).is_none());
    keys(&mut e, &mut s, &[ArrowRight, KeyJ, KeyI])?;
    enter(&mut e, &mut s, "9.25")?;
    for (after, before) in poses(&s).iter().zip(&original) {
        assert_eq!(after.at, [before.at[0] + 0.0625, 9.25, before.at[2]]);
        assert_eq!(after.rot, before.rot);
    }
    assert_eq!(e.history_depth(), (2, 0));
    send(&mut e, &mut s, KeyZ, None, Mods::CONTROL)?;
    for (after, before) in poses(&s).iter().zip(&original) {
        assert_eq!(after.at, [before.at[0] + 0.0625, 8., before.at[2]]);
    }
    send(&mut e, &mut s, KeyY, None, Mods::CONTROL)?;
    keys(&mut e, &mut s, &[Slash])?;
    enter(&mut e, &mut s, "scale")?;
    keys(&mut e, &mut s, &[KeyI])?;
    assert!(enter(&mut e, &mut s, "0").is_err());
    assert!(e.studio.state.input.is_some());
    assert_eq!(e.history_depth(), (2, 0));
    for t in poses(&s) {
        assert_eq!(t.at[1], 9.25);
        assert_eq!(t.scale, 1.);
    }
    keys(&mut e, &mut s, &[Escape, Escape])?;
    e.select_ids(&s, None, ids[1..].to_vec())?;
    e.paint_docks(&s, &cam);
    assert!(
        !e.studio.state.inspector.shared(),
        "a different group with the same active entity must opt in again"
    );
    Ok(())
}

#[test]
fn shared_fields_intersect_types_and_keep_individual_override_history() -> Result<()> {
    use voxel_scene::effects::Light;
    let (mut e, mut s, cam) = scene_dock("waystation")?;
    let mixed = ["first", "view"].map(|name| s.id(name).unwrap());
    e.select_ids(&s, None, mixed.to_vec())?;
    send(&mut e, &mut s, Digit3, None, Mods::CONTROL)?;
    send(&mut e, &mut s, KeyA, None, Mods::SHIFT)?;
    e.paint_docks(&s, &cam);
    let ins = &e.studio.state.inspector;
    assert_eq!(ins.get(6).unwrap().label, "Scale");
    assert!(ins.get(7).is_none(), "View fields must be excluded");
    let ids = ["first", "second", "third"].map(|name| s.id(&format!("{name}/lamp/light")).unwrap());
    let lamps = |s: &Scene| ids.map(|id| s.typed::<Light>(id).unwrap().clone());
    let before = lamps(&s);
    e.select_ids(&s, None, ids.to_vec())?;
    e.paint_docks(&s, &cam);
    send(&mut e, &mut s, Digit3, None, Mods::CONTROL)?;
    send(&mut e, &mut s, KeyA, None, Mods::SHIFT)?;
    keys(&mut e, &mut s, &[Slash])?;
    enter(&mut e, &mut s, "light intensity")?;
    e.paint_docks(&s, &cam);
    assert_eq!(
        e.studio.state.inspector.get(0).unwrap().range(),
        Some([13., 17.])
    );
    keys(&mut e, &mut s, &[KeyI])?;
    enter(&mut e, &mut s, "23")?;
    assert_eq!(lamps(&s).map(|x| x.intensity), [23.; 3]);
    keys(&mut e, &mut s, &[KeyU])?;
    assert_eq!(lamps(&s), before);
    keys(&mut e, &mut s, &[Backspace])?;
    assert_eq!(lamps(&s).map(|x| x.intensity), [13., 1., 1.]);
    keys(&mut e, &mut s, &[KeyU])?;
    assert_eq!(lamps(&s), before);
    Ok(())
}

#[test]
fn search_assets_directly_click_a_filtered_row_and_switch_views() -> Result<()> {
    let (mut e, mut s, cam) = scene_dock("waystation")?;
    let (e, s) = (&mut e, &mut s);
    keys(e, s, &[KeyA])?;
    send(e, s, KeyL, None, Mods::SHIFT)?;
    e.paint_docks(s, &cam);
    assert!(e.studio.state.gallery.list);
    assert_eq!(e.studio.state.gallery.columns, 1);
    keys(e, s, &[PageDown])?;
    assert!(e.studio.state.gallery.selected > 1);
    keys(e, s, &[PageUp, Slash])?;
    let search = "t:model -rail path:waystation";
    send(e, s, KeyT, Some(search), Mods::empty())?;
    e.paint_docks(s, &cam);
    let point = (0..1050)
        .map(|y| [415., y as f64])
        .find(|&p| matches!(e.studio.action(p), Some(Action::InspectAsset(2))))
        .context("list row not visible")?;
    e.cursor = Some(point);
    let count = s.stage().entities().len();
    assert_eq!(
        e.dock_pointer(s, None, Mods::empty())?,
        Some(Request::Handled)
    );
    e.dock_release();
    e.paint_docks(s, &cam);
    let g = &e.studio.state.gallery;
    assert_eq!(g.query, search);
    assert_eq!(g.get(), Some(&(Filter::Models, "beam".to_owned())));
    assert_eq!(e.studio.state.focus, Focus::Assets);
    assert_eq!(s.stage().entities().len(), count);
    send(e, s, KeyL, None, Mods::SHIFT)?;
    e.paint_docks(s, &cam);
    let g = &e.studio.state.gallery;
    assert!(!g.list);
    assert_eq!(g.get().unwrap().1, "beam");
    keys(e, s, &[Slash])?;
    send(e, s, KeyT, Some("t:sound"), Mods::empty())?;
    e.paint_docks(s, &cam);
    assert!(e.studio.state.gallery.get().is_none());
    keys(e, s, &[Escape])?;
    e.paint_docks(s, &cam);
    assert_eq!(e.studio.state.gallery.query, search);
    assert_eq!(e.studio.state.gallery.get().unwrap().1, "beam");
    Ok(())
}

#[test]
fn play_selection_is_transient_and_paused_pick_uses_the_game_viewport() -> Result<()> {
    let (dir, mut scene, mut editor, view, cam) = starter("core:empty")?;
    let (e, s) = (&mut editor, &mut scene);
    e.paint_docks(s, &cam);
    ex(e, s, "grid y 0")?;
    ex(e, s, "place column")?;
    e.update_scale(1.);
    e.move_pointer([
        view.offset.x as f64 + view.extent.width as f64 * 0.5,
        view.offset.y as f64 + view.extent.height as f64 * 0.5,
    ]);
    e.update_asset_preview(s, None, &cam, view)?;
    assert_eq!(e.asset_click(s, None, &cam, view)?, Some(true));
    let column = e.selected_id().unwrap();
    keys(e, s, &[Escape])?;
    ex(e, s, "new empty Student")?;
    let student = e.selected_id().unwrap();
    assert_ne!(student, column);
    ex(e, s, "project t:model")?;
    e.paint_docks(s, &cam);
    assert!(e.studio.state.library_open());
    let rev = s.inspection_revision();
    e.set_playing(Some(false));
    e.sample_runtime(s, None, &cam, 2.);
    e.paint_docks(s, &cam);
    assert!(!e.studio.state.library_open());
    assert_eq!(e.inspected_id(), Some(student));
    send(e, s, Digit1, None, Mods::CONTROL)?;
    keys(e, s, &[Slash])?;
    enter(e, s, "column")?;
    e.paint_docks(s, &cam);
    assert_eq!(e.inspected_id(), Some(column));
    assert_eq!(e.selected_id(), Some(student));
    keys(e, s, &[Enter, Slash])?;
    enter(e, s, "rotation")?;
    assert_eq!(e.studio.state.inspector.query, "rotation");
    e.set_play_capture(true);
    assert!(e
        .dock_key(s, None, Digit1, None, Mods::CONTROL, false)?
        .is_none());
    assert_eq!(e.studio.state.focus, Focus::Inspector);
    e.set_playing(Some(true));
    e.inspect_play_entity(None);
    e.paint_docks(s, &cam);
    assert_eq!(
        e.dock_pointer(s, None, Mods::empty())?,
        Some(Request::Handled)
    );
    assert_eq!(e.inspected_id(), Some(column));
    e.sample_runtime(s, None, &cam, 3.);
    e.paint_docks(s, &cam);
    assert_eq!(
        e.studio.state.runtime.as_ref().unwrap().position.unwrap().1,
        s.stage().placed(s.row_of(column).unwrap()).at
    );
    assert_eq!(s.inspection_revision(), rev);
    send(e, s, Digit6, None, Mods::CONTROL)?;
    e.set_playing(None);
    assert!(e.studio.state.post_game.is_some());
    e.paint_docks(s, &cam);
    assert_eq!(e.inspected_id(), Some(student));
    assert!(e.studio.state.library_open());
    assert_eq!(e.studio.state.library.query(), "t:model");
    assert!(e.studio.state.inspector.query.is_empty());
    assert!(e.studio.state.tree.query.is_empty());
    assert_eq!(s.inspection_revision(), rev);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
