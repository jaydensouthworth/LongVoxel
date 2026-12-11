//! Exercise the same creation, selection and history commands as the window.
use super::*;
use anyhow::Result;
use std::{fmt::Write, fs, time::Instant};
use voxel_scene::{Overrides, Registry};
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
        "layer":{"floor":(is:Generator(kind:"core:flat",with:(surface:"rock"))) }},
        entities:[(id:"start",parts:{"Spawn":(),"View":()}),"#,
    );
    let siblings: usize = std::env::var("LV_STRUCTURE_FAMILY")
        .unwrap_or_else(|_| "0".into())
        .parse()?;
    let lights_every = std::env::var("LV_STRUCTURE_LIGHTS")
        .ok()
        .map(|step| step.parse::<usize>())
        .transpose()?
        .unwrap_or(0);
    eprintln!(
        "structural profile rows={total} family size={siblings} light spacing={lights_every}"
    );
    for i in 1..total {
        let parts =
            if lights_every > 0 && (i % lights_every == 0 || [2, 50_000, 90_000].contains(&i)) {
                r#",parts:{"Light":(intensity:2.5)}"#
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
    let mut scene = Scene::read(&file, &Registry::core(), &Overrides::default())?;
    scene.voxels()?;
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
            if i == 1 {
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
    let upper = file.with_extension("overlay.ron");
    fs::write(
        &upper,
        format!(r#"(format:1,name:"overlay",role:Scene,layers:[File({file:?})])"#),
    )?;
    for (label, active, row) in [
        ("local near start", &file, 2),
        ("local interior", &file, 50_000),
        ("local near end", &file, 90_000),
        ("inherited interior", &upper, 50_000),
    ] {
        let mut scene = Scene::read(active, &Registry::core(), &Overrides::default())?;
        scene.voxels()?;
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
