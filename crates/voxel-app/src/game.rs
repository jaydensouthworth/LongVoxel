//! A headless walking game host. Inputs name gameplay actions and simulation ticks.
use anyhow::{ensure, Context, Result};
use glam::DVec3;
use serde::Deserialize;
use std::{collections::BTreeSet, path::Path, time::Duration};
use voxel_scene::{
    game::{GameLoop, TimePolicy},
    input::Action,
    Scene,
};
use voxel_sim::character::Character;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Run {
    duration_ms: u32,
    #[serde(default)]
    input: Vec<Input>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    tick: u64,
    action: Action,
    down: bool,
}

pub(super) fn run(mut scene: Scene, file: &Path, fps: u32) -> Result<()> {
    let recipe: Run = ron::from_str(
        &std::fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?,
    )
    .with_context(|| format!("game run {}", file.display()))?;
    ensure!(
        recipe.duration_ms > 0 && fps > 0,
        "game duration and presentation rate must be positive"
    );
    let mut player = Character::from_eye(scene.start().at.into());
    let (sin, cos) = f64::from(scene.start().yaw_deg).to_radians().sin_cos();
    let mut game = GameLoop::start(&mut scene, TimePolicy::default())?;
    let (mut collision, gravity) = game.scene().character_world()?;
    // A spawn may stand on a floor or start in midair.
    player.grounded = voxel_sim::character::sweep_box(
        &mut collision,
        player.centre_m,
        player.half_m,
        -DVec3::Y * f64::from(voxel_sim::VOXEL_M),
    )?
    .is_some_and(|h| h.normal[1] > 0 && h.fraction <= 1e-6);
    for input in recipe.input {
        ensure!(
            matches!(
                input.action,
                Action::MoveForward
                    | Action::MoveBackward
                    | Action::MoveLeft
                    | Action::MoveRight
                    | Action::Fast
                    | Action::Jump
            ),
            "the walking game does not use {:?}",
            input.action
        );
        game.command_at(input.tick, input)?;
    }
    let mut held = BTreeSet::new();
    let mut peak = player.eye().y;
    let mut applied = 0usize;
    let mut frames = 0u64;
    let mut shed = 0u128;
    let length = u64::from(recipe.duration_ms) * 1_000_000;
    let mut previous = 0;
    while previous < length {
        frames += 1;
        let end =
            (u128::from(frames) * 1_000_000_000 / u128::from(fps)).min(u128::from(length)) as u64;
        let frame = game.advance(
            Duration::from_nanos(end - previous),
            |scene, tick, inputs| {
                for (lo, hi) in scene.take_simulated_boxes() {
                    collision.forget(lo, hi);
                }
                for b in scene.take_placement_boxes() {
                    collision.forget(b.lo, b.hi);
                }
                let mut jump = false;
                for input in inputs {
                    applied += 1;
                    if input.down {
                        jump |= held.insert(input.action) && input.action == Action::Jump;
                    } else {
                        held.remove(&input.action);
                    }
                }
                let axis = |plus, minus| {
                    f64::from(i32::from(held.contains(&plus)) - i32::from(held.contains(&minus)))
                };
                let forward = axis(Action::MoveForward, Action::MoveBackward);
                let right = axis(Action::MoveRight, Action::MoveLeft);
                let direction =
                    DVec3::new(cos * forward - sin * right, 0., sin * forward + cos * right)
                        .normalize_or_zero();
                let speed = if held.contains(&Action::Fast) {
                    7.
                } else {
                    4.5
                };
                player.step(&mut collision, direction * speed, jump, gravity, tick.dt)?;
                peak = peak.max(player.eye().y);
                Ok(())
            },
        )?;
        shed += frame.discarded;
        previous = end;
    }
    let snapshot = game.scene().snapshot();
    println!("Game finished {} ticks over {frames} frames at {fps} Hz, {shed} discarded, {applied} inputs, player eye {:?}, peak {:.6} m",game.tick(),player.eye(),peak);
    if let Some(snapshot) = snapshot {
        for body in &snapshot.bodies {
            println!(
                "Body {} position {:?} rotation {:?}",
                body.id, body.cur.pos, body.cur.rot
            );
        }
    }
    game.stop()?;
    Ok(())
}
