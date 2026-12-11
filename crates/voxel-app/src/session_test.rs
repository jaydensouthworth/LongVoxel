//! Yard acceptance with a real streamer and the session's own stepped simulation.

use crate::scene_sim::{pour, prepare_tools};
use anyhow::{ensure, Result};
use glam::{DVec3, Quat, Vec3};
use std::path::Path;
use std::time::{Duration, Instant};
use voxel_engine::edit::Edited;
use voxel_engine::stream::{StreamInit, Streamer, TreeDesc};
use voxel_engine::world::{build_world, compare_trees, empty_when_refined, BuildParams, World};
use voxel_scene::{Overrides, Project, Registry, Scene, SimMode};

fn settle(stream: &Streamer, camera: [f64; 3]) -> Result<()> {
    let started = Instant::now();
    loop {
        stream.set_camera(camera);
        stream.drain(usize::MAX);
        if stream.settled() {
            return Ok(());
        }
        ensure!(
            started.elapsed() < Duration::from_secs(30),
            "yard streamer did not settle"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn stopping_a_yard_dig_pour_and_throw_restores_the_authored_world() -> Result<()> {
    let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let reg = Registry::core();
    let mut scene = Scene::read(&project.scene("yard"), &reg, &Overrides::default())?;
    let authored = |scene: &Scene| -> Result<Vec<_>> {
        scene
            .stack()
            .layers()
            .iter()
            .map(|l| Ok((l.text(Some(&reg)), std::fs::read(&l.path)?)))
            .collect()
    };
    let bytes = authored(&scene)?;
    let start = *scene.start();
    let camera = scene.anchor().map(f64::from);
    let units = 1.0 / scene.frame().voxel_m;
    let params = BuildParams {
        depth: scene.frame().depth,
        anchor_vox: camera.map(|m| m * units),
        gen_angle: 0.008,
        prefabs: None,
    };
    let source = scene.streaming_voxels()?;
    let materials = scene.materials().clone();
    let fresh = || build_world(source.as_ref(), &params, &materials);
    let before = fresh();
    let stream = Streamer::new(StreamInit {
        nodes: before.nodes.clone(),
        normals: bytemuck::cast_slice(&before.normals_packed).to_vec(),
        mats_used: before.material_count as u32,
        node_cap: before.nodes.len() as u32 * 2 + (1 << 17),
        mat_cap: before.material_count as u32 * 2 + (1 << 21),
        trees: vec![TreeDesc {
            corner: [0; 3],
            root: 0,
            depth: params.depth,
            source: source.clone(),
            units_per_m: units,
            offset: [0.; 3],
            prefabs: before.prefabs.clone(),
        }],
        registry: materials.clone(),
        gen_angle: params.gen_angle,
        built_for: camera,
        hysteresis: Some(1.0),
    });
    let compare_stream = |world: &World| -> Result<()> {
        settle(&stream, camera)?;
        stream
            .with_nodes(|nodes| {
                compare_trees(
                    nodes,
                    0,
                    before.prefabs.as_deref(),
                    &world.nodes,
                    0,
                    world.prefabs.as_deref(),
                    world.root_size_vox as i64,
                    &mut |at, size| empty_when_refined(source.as_ref(), &materials, at, size, 4),
                )
            })
            .map_err(anyhow::Error::msg)?;
        Ok(())
    };
    compare_stream(&before)?;

    let (breaker, library, settled) = scene.play_with(SimMode::Stepped, |scene, of| {
        let breaker = prepare_tools(scene, of)?;
        Ok((breaker, of.library.clone(), of.settled.clone()))
    })?;
    let session_edits = scene.voxels()?;
    let turf = [8080, 511, 8080];
    assert_eq!(session_edits.voxel(turf), 1);
    breaker.dig(Vec3::new(505.0, 32.0, 505.0), 1.5, 6.0, 96);
    let mut pieces = 0;
    for change in breaker.fallen(true) {
        pieces += change.models.len();
        stream.rebuild_world(change.lo, change.hi);
        scene.act(move |world| change.apply(world))?;
    }
    assert!(pieces > 0);
    assert_eq!(session_edits.voxel(turf), 0);

    let throw_at = DVec3::new(503.0, 36.0, 508.0);
    let body = library
        .body("yard:crate", throw_at, Quat::IDENTITY)
        .expect("yard crate");
    let (reply, result) = std::sync::mpsc::channel();
    scene.act(move |world| {
        let id = world
            .spawn(body.with_velocity(Vec3::X * 9.0, Vec3::new(1.1, 0.4, -0.8)))
            .index;
        let water = Vec3::new(490.0, 33.0, 485.0);
        let (tile, cell) = {
            let sheet = world.resource::<voxel_sim::sheet::Sheeted>();
            assert_eq!(sheet.sheets.depth_at(water.x as f64, water.z as f64), 0.0);
            sheet.sheets.cell_of(water.x as f64, water.z as f64)
        };
        let poured = pour(world, water, 0.75);
        reply.send((id, poured, tile, cell)).unwrap();
    })?;
    let first = scene.step_once()?;
    let (id, poured, tile, cell) = result.recv()?;
    assert!((poured? - (4.0 / 3.0) * std::f64::consts::PI * 0.75_f64.powi(3)).abs() < 1e-8);
    let first_pose = first
        .bodies
        .iter()
        .find(|p| p.id == id)
        .expect("thrown crate")
        .cur;
    for _ in 0..11 {
        scene.step_once()?;
    }
    let last = scene.snapshot().unwrap();
    let crate_pose = last
        .bodies
        .iter()
        .find(|p| p.id == id)
        .expect("crate in flight")
        .cur;
    assert!(crate_pose.pos.x > first_pose.pos.x + 1.0);
    assert!(
        last.sheets
            .iter()
            .any(|s| s.key == tile && s.deep[cell] > 0.0),
        "poured water missing from its cell in the simulation snapshot"
    );
    for (lo, hi) in std::mem::take(&mut *settled.lock().unwrap()) {
        stream.rebuild_world(lo, hi);
    }
    let playing = fresh();
    ensure!(
        bytemuck::cast_slice::<_, u8>(&playing.nodes)
            != bytemuck::cast_slice::<_, u8>(&before.nodes),
        "dig left the packed near tree unchanged"
    );
    compare_stream(&playing)?;

    let boxes = scene.stop()?;
    assert!(scene.snapshot().is_none());
    assert!(boxes
        .iter()
        .any(|(lo, hi)| (0..3).all(|a| lo[a] <= turf[a] && turf[a] <= hi[a])));
    for (lo, hi) in boxes {
        let (lo, hi) = Edited::reach(lo, hi);
        stream.rebuild_world(lo, hi);
    }
    // A retired worker writes after Stop, while the streamer is rebuilding.
    session_edits.edit(|layer| layer.set(turf, 4));
    assert_eq!(scene.voxels()?.voxel(turf), 1);
    assert_eq!(authored(&scene)?, bytes);
    assert_eq!(*scene.start(), start);
    let after = fresh();
    ensure!(
        bytemuck::cast_slice::<_, u8>(&after.nodes) == bytemuck::cast_slice::<_, u8>(&before.nodes),
        "near node bytes differ after Stop"
    );
    ensure!(
        after.materials_packed == before.materials_packed,
        "packed materials differ after Stop"
    );
    ensure!(
        after.normals_packed == before.normals_packed,
        "packed normals differ after Stop"
    );
    compare_stream(&after)?;
    Ok(())
}
