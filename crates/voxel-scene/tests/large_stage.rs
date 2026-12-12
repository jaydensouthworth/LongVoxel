//! CPU profile of the editor's scene-file open, placement edit and undo paths.
use anyhow::Result;
use std::fmt::Write;
use std::time::{Duration, Instant};
use voxel_scene::kinds::Transform;
use voxel_scene::{file::raw, Change, IdText, Layer, Overrides, Registry, Scene, Stack, Target};

#[test]
#[ignore = "100,000 authored rows; run explicitly to measure editor operations"]
fn edit_and_undo_one_of_many_authored_entities() -> Result<()> {
    let n: usize = std::env::var("LV_STAGE_ROWS")
        .unwrap_or_else(|_| "100000".into())
        .parse()?;
    assert!(n > 0);
    let lantern = std::env::var_os("LV_STAGE_LANTERN").is_some();
    let samples: usize = std::env::var("LV_DRAG_STEPS")
        .unwrap_or_else(|_| "1000".into())
        .parse()?;
    assert!(samples > 0);
    let mut text = String::from(
        r#"(
        format: 1, name: "many", role: Scene,
        defs: {
          "world": { "frame": (depth: 6, block: 16, voxel_m: 0.0625) },
          "material": { "rock": (id: 1, look: Hard(albedo: (0.3, 0.3, 0.3))) },
          "effect": { "glow": () },
          "model": { "post": (from: Made(by: "core:box", with: (size: (8, 16, 8), material: "rock"))) },
          "layer": { "ground": (is: Generator(kind: "core:flat", with: (surface: "rock"))),
                     "props": (is: Placed(by: List)) }
        },
        entities: [
          (id: "start", parts: { "Spawn": (), "View": () }),
"#,
    );
    for i in 0..n {
        writeln!(
            text,
            r#" (id: "post.{i:06}", parts: {{ "Placed": (layer: "props", model: "post"), "Transform": (at: ({}.0, 34.0, {}.0)) }}),"#,
            i % 256,
            i / 256
        )?;
    }
    if lantern {
        writeln!(
            text,
            r#" (id: "lamp", parent: Some("post.{:06}"), parts: {{ "Transform": (at: (0., 1., 0.)), "Emitter": (effect: "glow"), "Light": (intensity: 60.0) }}),"#,
            n - 1
        )?;
    }
    text.push_str("],)");
    let file = std::env::temp_dir().join(format!(
        "longvoxel-stage-{}-{n}.scene.ron",
        std::process::id()
    ));
    std::fs::write(&file, text)?;
    let reg = Registry::core();
    let over = Overrides::default();
    let start = Instant::now();
    let layer = Layer::read(&file)?;
    eprintln!("rows={n} parse {:?}", start.elapsed());
    let start = Instant::now();
    let stack = Stack::open_layer(layer, &reg, &over)?;
    eprintln!("rows={n} prepare {:?}", start.elapsed());
    let start = Instant::now();
    let stage = stack.compose(&reg)?;
    eprintln!("rows={n} compose {:?}", start.elapsed());
    let start = Instant::now();
    for (i, record) in stage.entities().iter().enumerate() {
        assert_eq!(stage.row(&record.id.0), Some(i));
    }
    eprintln!("rows={n} lookup-all {:?}", start.elapsed());
    drop(stage);
    let start = Instant::now();
    let mut scene = Scene::of(stack, &reg, &over)?;
    scene.voxels()?;
    eprintln!("rows={n} open-and-place {:?}", start.elapsed());
    if let Ok(value) = std::env::var("LV_STAGE_GROUP") {
        let start = Instant::now();
        let indexed = scene.spatial()?.len();
        eprintln!("indexed {indexed} in {:?}", start.elapsed());
        for size in value.split(',') {
            measure_group(&mut scene, n, size.parse()?, samples)?;
        }
        std::fs::remove_file(file)?;
        return Ok(());
    }
    if let Ok(value) = std::env::var("LV_REBUILD_PLANS") {
        let trials = value.parse::<usize>()?;
        assert!(trials > 0);
        let mut timings = Vec::with_capacity(trials);
        for _ in 0..trials {
            let change = Change::Set {
                target: Target::Def("world".into(), "frame".into()),
                kind: String::new(),
                field: "place_seed".into(),
                value: Some(raw("173")?),
            };
            let start = Instant::now();
            let plan = scene.plan_world_change(change)?;
            timings.push(start.elapsed());
            drop(plan);
        }
        timings.sort_unstable();
        eprintln!(
            "rows={n} rebuild-plans={trials} median={:?} p99={:?} max={:?}",
            timings[trials / 2],
            timings[trials * 99 / 100],
            timings[trials - 1]
        );
    }
    let id = format!("post.{:06}", n - 1);
    let start = Instant::now();
    let undo = scene.apply(Change::Set {
        target: Target::Entity(IdText(id.clone())),
        kind: "Transform".into(),
        field: "at".into(),
        value: Some(raw("(123.25, 38.0, 401.0)")?),
    })?;
    eprintln!("rows={n} apply {:?}", start.elapsed());
    assert_eq!(
        scene.stage().placed(scene.stage().row(&id).unwrap()).at,
        [123.25, 38., 401.]
    );
    let start = Instant::now();
    scene.apply(undo)?;
    eprintln!("rows={n} undo {:?}", start.elapsed());
    assert_eq!(
        scene.stage().placed(scene.stage().row(&id).unwrap()).at,
        [((n - 1) % 256) as f64, 34., ((n - 1) / 256) as f64]
    );
    let number = IdText(id.clone()).id()?;
    let canonical = Layer::read(&file)?.text(Some(&reg));
    let mut first_inverse = None;
    let positions = |i: usize| [350. + (i % 128) as f64 / 16., 42., 401.];
    for live in [false, true] {
        let mut durations = Vec::with_capacity(samples);
        scene.take_placement_boxes();
        for i in 0..samples {
            let at = positions(i);
            let pose = Transform {
                at,
                ..Default::default()
            };
            let tick = Instant::now();
            if live {
                scene.set(number, &pose)?;
            } else {
                let change = Change::Set {
                    target: Target::Entity(IdText(id.clone())),
                    kind: "Transform".into(),
                    field: "at".into(),
                    value: Some(raw(&ron::to_string(&at)?)?),
                };
                let undo = scene.apply(change)?;
                if i == 0 {
                    first_inverse = Some(undo);
                }
            }
            let boxes = scene.take_placement_boxes();
            assert_eq!(boxes.len(), 2, "old and new placement bounds for drag {i}");
            let cell = at.map(|metres| (metres * 16.).floor() as i64);
            let hit = scene.pick_placed_at(cell)?.expect("dragged post");
            assert_eq!(hit.id, number);
            assert!(scene.voxels()?.voxel(cell) != 0);
            if lantern {
                assert_eq!(scene.effects().emitters[0].pos, [at[0], at[1] + 1., at[2]]);
            }
            durations.push(tick.elapsed());
        }
        durations.sort_unstable();
        let percentile = |p: usize| -> Duration { durations[(samples * p).div_ceil(100) - 1] };
        eprintln!(
            "rows={n} {} drag+pick samples={samples} lantern={lantern} median={:?} p99={:?} max={:?}",
            if live { "typed preview" } else { "authored" },
            percentile(50),
            percentile(99),
            durations.last().unwrap()
        );
        if live {
            assert!(scene.save()?.is_empty());
            assert_eq!(std::fs::read_to_string(&file)?, canonical);
        } else {
            scene.save()?;
            let reopen = Scene::of(Stack::open(&file, &reg, &over)?, &reg, &over)?;
            let row = reopen.stage().row(&id).unwrap();
            assert_eq!(reopen.stage().placed(row).at, positions(samples - 1));
            drop(reopen);
            scene.apply(first_inverse.take().unwrap())?;
            scene.save()?;
            assert_eq!(std::fs::read_to_string(&file)?, canonical);
        }
    }
    std::fs::remove_file(file)?;
    Ok(())
}

fn measure_group(scene: &mut Scene, n: usize, group: usize, samples: usize) -> Result<()> {
    use glam::DVec3;
    use voxel_scene::SelectionTransform;
    assert!((1..=n).contains(&group));
    let ids: Vec<_> = (0..group)
        .map(|i| scene.id(&format!("post.{:06}", i * n / group)).unwrap())
        .collect();
    let mut times = Vec::with_capacity(samples);
    let mut history = Vec::with_capacity(samples);
    let base = scene.placed_bounds(ids[0])?;
    for i in 0..=samples {
        let delta = SelectionTransform {
            translation: DVec3::new(0.125, 1. + (i % 8) as f64 / 16., 0.),
            ..Default::default()
        };
        let start = Instant::now();
        let undo = scene.apply(scene.transform_selection(&ids, delta)?)?;
        let duration = start.elapsed();
        assert_eq!(
            scene.placed_bounds(ids[0])?,
            scene.spatial()?.bounds(ids[0])
        );
        assert_ne!(scene.spatial()?.bounds(ids[0]), base);
        scene.take_placement_boxes();
        let start = Instant::now();
        scene.apply(undo)?;
        let elapsed = start.elapsed();
        assert_eq!(scene.spatial()?.bounds(ids[0]), base);
        scene.take_placement_boxes();
        if i == 0 {
            eprintln!("group={group} cold {duration:?} undo {elapsed:?}");
        } else {
            times.push(duration);
            history.push(elapsed);
        }
    }
    for (name, mut values) in [("edit", times), ("undo", history)] {
        values.sort_unstable();
        eprintln!(
            "group={group} {name} median {:?} p99 {:?} worst {:?}",
            values[samples / 2],
            values[samples * 99 / 100],
            values.last().unwrap()
        );
    }
    Ok(())
}
