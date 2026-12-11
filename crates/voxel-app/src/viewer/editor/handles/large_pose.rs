//! Exercise worker publication, cancellation and the final mouse release.
use super::*;
use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};
use voxel_scene::{kinds::Transform, Change, IdText, Overrides, Registry};
use winit::keyboard::{KeyCode, ModifiersState};

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn fixture(tag: &str, size: [u32; 3]) -> Result<(Fixture, Scene)> {
    let dir = std::env::temp_dir().join(format!("longvoxel-pose-{tag}-{}", std::process::id()));
    fs::create_dir_all(&dir)?;
    let file = dir.join("studio.scene.ron");
    let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/camera-preview.layer.ron");
    let [x, y, z] = size;
    fs::write(
        &file,
        format!(
            r#"(format:1,name:"model pose",role:Scene,layers:[File({base:?})],
        defs:{{"model":{{"box":(from:Made(by:"core:box",with:(size:({x},{y},{z}),material:"red")))}}}},
        entities:[(id:"gallery",parent:Some("mount"),parts:{{"Placed":(model:"box",layer:"props"),
        "Transform":(at:(-250000.125,8,300000.25),rot:Yaw(-17),scale:0.5)}}),
        (id:"wing",parent:Some("gallery"),parts:{{"Placed":(model:"box",layer:"props"),
        "Transform":(at:(3.5,0,-2.25),rot:Yaw(13),scale:0.5)}})])"#
        ),
    )?;
    let scene = Scene::read(&file, &Registry::core(), &Overrides::default())?;
    scene.voxels()?;
    Ok((Fixture(dir), scene))
}

fn drag(editor: &mut Editor, scene: &Scene, id: Id, amount: f64) -> Result<()> {
    editor.toggle(true);
    editor.select_row(scene, None, scene.stage().row("gallery").unwrap())?;
    editor.set_tool(Tool::Rotate);
    let initial = scene.stage().placed(scene.stage().row("gallery").unwrap());
    let view = Rect {
        x: 0,
        y: 0,
        w: 1600,
        h: 900,
    };
    let cam = Camera {
        pos: DVec3::from(initial.at) - DVec3::X * 6.,
        yaw: 0.,
        pitch: 0.,
        fov_y: 1.,
    };
    editor.drag_serial = editor.drag_serial.wrapping_add(1);
    editor.drag = Some(Drag {
        view: View::new(&cam, view),
        grip: Grip {
            axis: 1,
            at: initial.at.into(),
            direction: DVec3::Y,
            screen_direction: DVec2::X,
            pixel: DVec2::ZERO,
            rect: view,
            pixels_per_unit: 100.,
        },
        pressed: DVec2::ZERO,
        id,
        delta: DVec3::ZERO,
        tool: Tool::Rotate,
        amount,
        initial,
        initial_bounds: scene.placed_bounds(id)?.unwrap(),
        source: scene.placed_model_grid(id)?,
        voxel_m: scene.frame().voxel_m,
    });
    Ok(())
}

fn settle(editor: &mut Editor, scene: &mut Scene, mut sample: impl FnMut(Duration)) -> Result<()> {
    let until = Instant::now() + Duration::from_secs(30);
    loop {
        let t = Instant::now();
        editor.sync_drag_preview(scene)?;
        sample(t.elapsed());
        if editor.pose_job.is_none() && !editor.releasing_drag {
            return Ok(());
        }
        anyhow::ensure!(
            Instant::now() < until,
            "worker never published the final pose"
        );
        std::thread::sleep(Duration::from_micros(100));
    }
}

#[test]
fn returning_the_pointer_keeps_the_pose_already_on_screen() -> Result<()> {
    let (_files, mut scene) = fixture("return", [96, 53, 64])?;
    let id = scene.id("gallery").unwrap();
    let mut editor = Editor::default();
    drag(&mut editor, &scene, id, 0.43)?;
    settle(&mut editor, &mut scene, |_| {})?;
    let displayed = scene.typed::<Transform>(id).unwrap().clone();
    let revision = scene.inspection_revision();
    editor.drag.as_mut().unwrap().amount = -0.35;
    assert!(!editor.sync_drag_preview(&mut scene)?);
    editor.drag.as_mut().unwrap().amount = 0.43;
    settle(&mut editor, &mut scene, |_| {})?;
    assert_eq!(scene.inspection_revision(), revision);
    assert_eq!(*scene.typed::<Transform>(id).unwrap(), displayed);
    Ok(())
}

#[test]
fn cancelled_stale_and_released_jobs_preserve_exact_geometry_and_history() -> Result<()> {
    let (files, mut scene) = fixture("history", [96, 53, 64])?;
    let file = files.0.join("studio.scene.ron");
    let original_file = fs::read(&file)?;
    let id = scene.id("gallery").unwrap();
    let wing = scene.id("wing").unwrap();
    let original = scene.typed::<Transform>(id).unwrap().clone();
    let original_bounds = scene.placed_bounds(wing)?;
    let mut editor = Editor::default();
    drag(&mut editor, &scene, id, 0.63)?;
    assert!(!editor.sync_drag_preview(&mut scene)?);
    assert!(editor.pose_job.is_some());
    assert_eq!(*scene.typed::<Transform>(id).unwrap(), original);
    assert!(editor.cancel_drag());
    settle(&mut editor, &mut scene, |_| {})?;
    assert_eq!(scene.placed_bounds(wing)?, original_bounds);

    drag(&mut editor, &scene, id, 0.45)?;
    assert!(!editor.sync_drag_preview(&mut scene)?);
    assert!(editor.pose_job.is_some());
    // Supersede the pending job, including a stage-revision change, before
    // releasing. The job must never overwrite that change or commit its pose.
    scene.apply(Change::Rename {
        id: IdText("wing".into()),
        name: "Renamed wing".into(),
    })?;
    editor.drag.as_mut().unwrap().amount = -0.71;
    let expected = editor.drag.unwrap().pose();
    editor.release_drag(&mut scene)?;
    assert!(editor.releasing_drag);
    editor.move_pointer([999., 20.]);
    settle(&mut editor, &mut scene, |_| {})?;
    assert!(editor.drag.is_none());
    let at = scene.stage().row("gallery").unwrap();
    assert!(scene.stage().placed(at).rot.abs_diff_eq(expected.rot, 1e-5));
    assert_eq!(scene.stage().entity("wing").unwrap().name, "Renamed wing");
    assert_ne!(scene.placed_bounds(wing)?, original_bounds);
    assert_eq!(fs::read(&file)?, original_file);
    scene.save()?;
    let fresh = Scene::read(&file, &Registry::core(), &Overrides::default())?;
    assert_eq!(fresh.placed_bounds(wing)?, scene.placed_bounds(wing)?);
    let bounds = scene.placed_bounds(id)?.unwrap();
    let lo = DVec3::from(bounds.lo) / scene.frame().voxel_m;
    let hi = DVec3::from(bounds.hi) / scene.frame().voxel_m;
    let source = scene.voxels()?;
    let oracle = fresh.voxels()?;
    let mut occupied = 0;
    for x in (lo.x as i64..hi.x as i64).step_by(5) {
        for y in (lo.y as i64..hi.y as i64).step_by(7) {
            for z in (lo.z as i64..hi.z as i64).step_by(5) {
                let v = source.voxel([x, y, z]);
                assert_eq!(v, oracle.voxel([x, y, z]));
                occupied += usize::from(v == 2);
            }
        }
    }
    assert!(occupied > 0);
    editor.key(&mut scene, KeyCode::KeyZ, ModifiersState::CONTROL)?;
    assert_eq!(*scene.typed::<Transform>(id).unwrap(), original);
    assert_eq!(scene.placed_bounds(wing)?, original_bounds);
    Ok(())
}

#[test]
#[ignore = "8 MiB placed asset and transformed child; release CPU profile"]
fn rotate_large_model_without_blocking_the_editor() -> Result<()> {
    let (_files, mut scene) = fixture("profile", [256, 128, 256])?;
    let id = scene.id("gallery").unwrap();
    let mut editor = Editor::default();
    let mut submit = Vec::new();
    let mut poll = Vec::new();
    let mut release = Vec::new();
    let mut undo = Vec::new();
    let mut redo = Vec::new();
    let mut end_to_end = Vec::new();
    for n in 0..41 {
        drag(&mut editor, &scene, id, 0.22 + f64::from(n) * 0.003)?;
        let start = Instant::now();
        assert!(!editor.sync_drag_preview(&mut scene)?);
        let sent = start.elapsed();
        assert!(editor.pose_job.is_some());
        let mut peak = Duration::ZERO;
        settle(&mut editor, &mut scene, |dt| peak = peak.max(dt))?;
        let displayed = start.elapsed();
        let t = Instant::now();
        editor.release_drag(&mut scene)?;
        let committed = t.elapsed();
        let t = Instant::now();
        editor.key(&mut scene, KeyCode::KeyZ, ModifiersState::CONTROL)?;
        let reversed = t.elapsed();
        let t = Instant::now();
        editor.key(&mut scene, KeyCode::KeyY, ModifiersState::CONTROL)?;
        let reapplied = t.elapsed();
        editor.key(&mut scene, KeyCode::KeyZ, ModifiersState::CONTROL)?;
        if n != 0 {
            submit.push(sent);
            poll.push(peak);
            release.push(committed);
            undo.push(reversed);
            redo.push(reapplied);
            end_to_end.push(displayed);
        }
    }
    for (what, mut v) in [
        ("submit", submit),
        ("peak poll/publish per pose", poll),
        ("release", release),
        ("undo", undo),
        ("redo", redo),
        ("time to displayed scene", end_to_end),
    ] {
        v.sort();
        eprintln!(
            "{what}: median {:?}, p95 {:?}, worst {:?} (40 poses)",
            v[20], v[37], v[39]
        );
    }
    Ok(())
}
