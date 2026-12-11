//! Exercise the same creation, selection and history commands as the window.
use super::*;
use anyhow::Result;
use std::{fmt::Write, fs, time::Instant};
use voxel_scene::{kinds::Placed, Change, IdText, Overrides, Record, Registry};
use winit::keyboard::{KeyCode, ModifiersState};

#[test]
#[ignore = "100,000 authored entities; structural editor CPU profile"]
fn structural_100k_profile() -> Result<()> {
    let total = 100_000;
    let count: usize = std::env::var("LV_STRUCTURE_SAMPLES")
        .unwrap_or_else(|_| "100".into())
        .parse()?;
    assert!(count > 0);
    let mut text = String::from(
        r#"(format:1,name:"many",role:Scene,
        defs:{"world":{"frame":(depth:6,block:16,voxel_m:0.0625)},"material":{"rock":(id:1,look:Hard(albedo:(0.3,0.3,0.3)))},
        "layer":{"floor":(is:Generator(kind:"core:flat",with:(surface:"rock")))"#,
    );
    let siblings: usize = std::env::var("LV_STRUCTURE_FAMILY")
        .unwrap_or_else(|_| "0".into())
        .parse()?;
    let lights_every = std::env::var("LV_STRUCTURE_LIGHTS")
        .ok()
        .map(|step| step.parse::<usize>())
        .transpose()?
        .unwrap_or(0);
    let models_every = std::env::var("LV_STRUCTURE_MODELS")
        .ok()
        .map(|step| step.parse::<usize>())
        .transpose()?
        .unwrap_or(0);
    let grid = std::env::var_os("LV_STRUCTURE_GRID").is_some();
    if models_every > 0 {
        text.push_str(
            r#","props":(is:Placed(by:List))},
            "model":{"rock":(from:Made(by:"core:box",with:(size:(16,16,16),material:"rock")))"#,
        );
        assert_eq!(lights_every, 0, "measure lights and models separately");
    }
    let reparent = std::env::var_os("LV_STRUCTURE_REPARENT").is_some();
    if reparent {
        text.push_str(r#"}},entities:[(id:"start",parts:{"Spawn":(),"View":(),"Transform":(at:(-3.75,12.5,371.125))}),"#);
    } else {
        text.push_str(r#"}},entities:[(id:"start",parts:{"Spawn":(),"View":()}),"#);
    }
    eprintln!(
        "structural profile rows={total} family size={siblings} light spacing={lights_every} model spacing={models_every} grid={grid}"
    );
    for i in 1..total {
        let spatial;
        let parts = if lights_every > 0
            && (i % lights_every == 0 || [2, 50_000, 90_000].contains(&i))
        {
            r#",parts:{"Light":(intensity:2.5)}"#
        } else if models_every > 0 && (i % models_every == 0 || [2, 50_000, 90_000].contains(&i)) {
            if grid {
                // Distinct offsets, different rotations and metre coordinates far
                // from the origin. Keep the model set small and warm.
                let family = siblings.max(1);
                let member = (i - 1) % family;
                let group = (i - 1) / family;
                let (x, z, yaw) = if member == 0 {
                    (
                        2_000_000 + 128 * (group % 64),
                        2_000_000 + 128 * (group / 64),
                        0,
                    )
                } else {
                    (2 * (member % 32), 2 * (member / 32), (i % 8) * 45)
                };
                spatial = format!(
                    r#",parts:{{"Transform":(at:({x}.125,1.,-{z}.25),rot:Yaw({yaw}.)),"Placed":(model:"rock",layer:"props")}}"#
                );
                &spatial
            } else {
                r#",parts:{"Transform":(),"Placed":(model:"rock",layer:"props")}"#
            }
        } else {
            ""
        };
        if siblings > 1 && (i - 1) % siblings != 0 {
            let parent = i - (i - 1) % siblings;
            writeln!(
                text,
                r#"(id:"item.{i:06}",name:"Item {i}",parent:Some("item.{parent:06}"){parts}),"#
            )?;
        } else {
            writeln!(text, r#"(id:"item.{i:06}",name:"Item {i}"{parts}),"#)?;
        }
    }
    text.push_str("])");
    let file = std::env::temp_dir().join(format!("lv-structural-{}.scene.ron", std::process::id()));
    fs::write(&file, text)?;
    let upper = file.with_extension("overlay.ron");
    fs::write(
        &upper,
        format!(r#"(format:1,name:"overlay",role:Scene,layers:[File({file:?})])"#),
    )?;
    if std::env::var_os("LV_STRUCTURE_BRANCH").is_some() {
        assert!(siblings > 1);
        let root = 1 + (50_000 - 1) / siblings * siblings;
        let range = root..(root + siblings).min(total);
        let boxes = range
            .clone()
            .filter(|&i| {
                models_every > 0 && (i % models_every == 0 || [2, 50_000, 90_000].contains(&i))
            })
            .count();
        for (label, path) in [("local", &file), ("inherited", &upper)] {
            let mut scene = Scene::read(path, &Registry::core(), &Overrides::default())?;
            scene.voxels()?;
            scene.take_placement_boxes();
            let mut editor = Editor::default();
            editor.toggle(true);
            editor.select_row(&scene, None, root)?;
            let selected = editor.selected_id();
            let ctrl = ModifiersState::CONTROL;
            if reparent {
                use voxel_scene::ReparentMode::{KeepLocal, KeepWorld};
                let id = selected.unwrap();
                let parent = scene.id("start").unwrap();
                let before = scene.stage().placed(root);
                for mode in [KeepWorld, KeepLocal] {
                    let mut costs = [Vec::new(), Vec::new()];
                    for sample in 0..=count {
                        for (op, samples) in costs.iter_mut().enumerate() {
                            let start = Instant::now();
                            if op == 0 {
                                let change = scene.reparent_branch(id, Some(parent), mode)?;
                                editor.apply_edit(&mut scene, change)?;
                            } else {
                                assert!(editor.key(&mut scene, KeyCode::KeyZ, ctrl)?);
                            }
                            editor.refresh(&scene, None)?;
                            editor.update_scale(1.);
                            let elapsed = start.elapsed();
                            if sample > 0 {
                                samples.push(elapsed);
                            }
                            let after = scene.stage().placed(root);
                            let moved = mode == KeepLocal && op == 0;
                            assert_eq!(before != after, moved);
                            assert_eq!(
                                scene.take_placement_boxes().len(),
                                if mode == KeepLocal { 2 * boxes } else { 0 }
                            );
                            assert_eq!(scene.stage().entities()[root].parent.is_some(), op == 0);
                            assert_eq!(editor.selected_id(), selected);
                        }
                    }
                    for (step, mut samples) in ["apply", "undo"].into_iter().zip(costs) {
                        samples.sort();
                        eprintln!(
                            "structural parent {label} {mode:?} {step} len={} n={count} p50={:?} p99={:?} max={:?}",
                            range.len(),samples[count.div_ceil(2)-1],samples[(99*count).div_ceil(100)-1],samples[count-1]
                        );
                    }
                }
                continue;
            }
            let steps = [
                ("duplicate", KeyCode::KeyD, ctrl),
                ("undo duplicate", KeyCode::KeyZ, ctrl),
                ("delete", KeyCode::Delete, ModifiersState::empty()),
                ("undo delete", KeyCode::KeyZ, ctrl),
            ];
            let mut costs = steps.map(|_| Vec::new());
            for sample in 0..=count {
                for (i, &(_, key, mods)) in steps.iter().enumerate() {
                    let start = Instant::now();
                    assert!(editor.key(&mut scene, key, mods)?);
                    editor.refresh(&scene, None)?;
                    editor.update_scale(1.);
                    let elapsed = start.elapsed();
                    assert_eq!(scene.take_placement_boxes().len(), boxes);
                    let expected = match i {
                        0 => total + range.len(),
                        2 if label == "local" => total - range.len(),
                        _ => total,
                    };
                    assert_eq!(scene.stage().entities().len(), expected);
                    if sample > 0 {
                        costs[i].push(elapsed);
                    }
                }
                assert_eq!(editor.selected_id(), selected);
            }
            for ((step, _, _), mut samples) in steps.into_iter().zip(costs) {
                samples.sort();
                eprintln!(
                    "structural branch {label} {step} len={} n={count} p50={:?} p99={:?} max={:?}",
                    range.len(),
                    samples[count.div_ceil(2) - 1],
                    samples[(99 * count).div_ceil(100) - 1],
                    samples[count - 1]
                );
            }
        }
        fs::remove_file(upper)?;
        fs::remove_file(file)?;
        return Ok(());
    }
    let mut scene = Scene::read(&file, &Registry::core(), &Overrides::default())?;
    scene.voxels()?;
    scene.take_placement_boxes();
    let mut editor = Editor::default();
    editor.toggle(true);
    editor.select_row(&scene, None, 99_999)?;
    let parent = editor.selected_id();
    let initial_lights = scene.local_lights().1.len();
    let camera = Camera {
        pos: DVec3::new(2_000_000.125, 5., -2_000_000.25),
        yaw: 0.3,
        pitch: -0.2,
        fov_y: 1.,
    };
    let mods = ModifiersState::empty();
    let ctrl = ModifiersState::CONTROL;
    let keys = [
        "new/cancel",
        "add",
        "duplicate",
        "delete",
        "undo delete",
        "undo duplicate",
        "undo add",
    ];
    let mut times = keys.map(|_| Vec::new());
    let mut cold = Vec::new();
    for sample in 0..=count {
        for (i, key) in keys.iter().enumerate() {
            if i == 1 && models_every == 0 {
                editor
                    .creation_key(&mut scene, camera, 1., KeyCode::KeyN, None, mods, false)
                    .unwrap()?;
                if lights_every > 0 {
                    editor
                        .creation_key(
                            &mut scene,
                            camera,
                            1.,
                            KeyCode::ArrowRight,
                            None,
                            mods,
                            false,
                        )
                        .unwrap()?;
                }
            }
            let tick = Instant::now();
            match *key {
                "new/cancel" => {
                    editor
                        .creation_key(&mut scene, camera, 1., KeyCode::KeyN, None, mods, false)
                        .unwrap()?;
                    editor
                        .creation_key(&mut scene, camera, 1., KeyCode::Escape, None, mods, false)
                        .unwrap()?;
                    editor.close_browser();
                }
                "add" if models_every > 0 => {
                    let name = IdText::mint();
                    let model = Record::new(&name.0, "Rock")
                        .with(&voxel_scene::kinds::Transform {
                            at: camera.pos.into(),
                            ..Default::default()
                        })?
                        .with(&Placed {
                            model: "rock".into(),
                            layer: "props".into(),
                        })?;
                    editor.apply_and_select(&mut scene, Change::Add(model), Some(name.id()?))?;
                }
                "add" => {
                    assert!(editor
                        .creation_key(&mut scene, camera, 1., KeyCode::Enter, None, mods, false)
                        .unwrap()?);
                }
                "duplicate" => {
                    assert!(editor.key(&mut scene, KeyCode::KeyD, ctrl)?);
                }
                "delete" => {
                    assert!(editor.key(&mut scene, KeyCode::Delete, mods)?);
                }
                _ => {
                    assert!(editor.key(&mut scene, KeyCode::KeyZ, ctrl)?);
                }
            }
            editor.refresh(&scene, None)?;
            editor.update_scale(1.);
            let elapsed = tick.elapsed();
            if models_every > 0 {
                assert_eq!(scene.take_placement_boxes().len(), usize::from(i != 0));
            }
            if lights_every > 0 {
                assert_eq!(
                    scene.local_lights().1.len(),
                    initial_lights + [0, 1, 2, 1, 2, 1, 0][i]
                );
            }
            if sample > 0 {
                times[i].push(elapsed);
            } else {
                cold.push(elapsed);
            }
        }
        assert_eq!(parent, editor.selected_id());
        assert_eq!(scene.stage().entities().len(), total);
    }
    for ((key, mut times), first) in keys.into_iter().zip(times).zip(cold) {
        times.sort();
        let q = |p: usize| times[(p * count).div_ceil(100) - 1];
        eprintln!(
            "structural {key} rows={total} n={count} first={first:?} p50={:?} p99={:?} max={:?}",
            q(50),
            q(99),
            q(100)
        );
    }
    // Arbitrary interior physical removal and an inherited off opinion have different
    // semantics. Measure both using the same real Delete/Undo selection commands.
    for (label, active, row) in [
        ("local near start", &file, 2),
        ("local interior", &file, 50_000),
        ("local near end", &file, 90_000),
        ("inherited interior", &upper, 50_000),
    ] {
        let mut scene = Scene::read(active, &Registry::core(), &Overrides::default())?;
        scene.voxels()?;
        scene.take_placement_boxes();
        let mut editor = Editor::default();
        editor.toggle(true);
        editor.select_row(&scene, None, row)?;
        let selected = editor.selected_id();
        let mut costs = [Vec::new(), Vec::new()];
        for sample in 0..=count {
            for (i, code, mods) in [(0, KeyCode::Delete, mods), (1, KeyCode::KeyZ, ctrl)] {
                let start = Instant::now();
                assert!(editor.key(&mut scene, code, mods)?);
                editor.refresh(&scene, None)?;
                editor.update_scale(1.);
                let elapsed = start.elapsed();
                if models_every > 0 {
                    assert_eq!(scene.take_placement_boxes().len(), 1);
                }
                if sample > 0 {
                    costs[i].push(elapsed);
                }
            }
            assert_eq!(editor.selected_id(), selected);
        }
        for (name, mut costs) in ["delete", "undo"].into_iter().zip(costs) {
            costs.sort();
            eprintln!(
                "structural {label} {name} n={count} p50={:?} p99={:?} max={:?}",
                costs[count.div_ceil(2) - 1],
                costs[(99 * count).div_ceil(100) - 1],
                costs[count - 1]
            );
        }
    }
    fs::remove_file(upper)?;
    fs::remove_file(file)?;
    Ok(())
}
