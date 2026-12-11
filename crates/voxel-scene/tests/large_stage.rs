//! CPU profile of the editor's scene-file open, placement edit and undo paths.
use anyhow::Result;
use std::fmt::Write;
use std::time::Instant;
use voxel_scene::{file::raw, Change, IdText, Layer, Overrides, Registry, Scene, Stack, Target};

#[test]
#[ignore = "100,000 authored rows; run explicitly to measure editor operations"]
fn edit_and_undo_one_of_many_authored_entities() -> Result<()> {
    let n: usize = std::env::var("LV_STAGE_ROWS")
        .unwrap_or_else(|_| "100000".into())
        .parse()?;
    assert!(n > 0);
    let mut text = String::from(
        r#"(
        format: 1, name: "many", role: Scene,
        defs: {
          "world": { "frame": (depth: 6, block: 16, voxel_m: 0.0625) },
          "material": { "rock": (id: 1, look: Hard(albedo: (0.3, 0.3, 0.3))) },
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
    std::fs::remove_file(file)?;
    Ok(())
}
