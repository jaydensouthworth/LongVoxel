//! A headless walking game host. Inputs name gameplay actions and simulation ticks.
mod slot;
mod world;
use anyhow::{ensure, Context, Result};
use glam::DVec3;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};
use voxel_scene::{
    game::{GameClock, GameLoop, TimePolicy},
    input::Action,
    Scene,
};
use voxel_sim::{character::Character, physics::RigidCheckpoint};
use world::{Event, WorldAction};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Slot {
    pub(super) scene: String,
    #[serde(skip)]
    pub(super) recovered: bool,
    basis: u64,
    remaining_ms: u32,
    player: Character,
    held: BTreeSet<Action>,
    peak: f64,
    applied: u64,
    clock: GameClock<Input>,
    physics: Option<RigidCheckpoint>,
    #[serde(default, skip_serializing_if = "voxel_scene::SessionEdits::is_empty")]
    terrain: voxel_scene::SessionEdits,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    events: BTreeMap<u64, Vec<WorldAction>>,
}

fn walking_action(action: Action) -> bool {
    matches!(
        action,
        Action::MoveForward
            | Action::MoveBackward
            | Action::MoveLeft
            | Action::MoveRight
            | Action::Fast
            | Action::Jump
    )
}

// This host owns player input and character state. Other games can use the
// same clock/physics checkpoint APIs with their own registered state.
fn save_basis(scene: &Scene, saved: Option<u64>) -> Result<u64> {
    for part in scene.sim_parts() {
        ensure!(
            part == "physics",
            "walking save v1 does not support the {part} simulation"
        );
    }
    for (i, row) in scene.stage().entities().iter().enumerate() {
        if !scene.stage().in_use(i) {
            continue;
        }
        for (name, _) in row.parts.iter() {
            if scene
                .registry()
                .part_kind(name)
                .is_some_and(|k| k.home == voxel_scene::Home::Sim)
            {
                ensure!(
                    matches!(name, "Body" | "Motion"),
                    "walking save v1 does not support the {name} component"
                );
            }
        }
    }
    scene.check_game_save_basis(saved)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Run {
    duration_ms: u32,
    #[serde(default)]
    input: Vec<Input>,
    #[serde(default)]
    world: Vec<Event>,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Input {
    tick: u64,
    action: Action,
    down: bool,
}

pub(super) fn run(mut scene: Scene, args: &super::Args, saved: Option<Slot>) -> Result<()> {
    let fps = args.game_fps;
    ensure!(fps > 0, "game presentation rate must be positive");
    let basis = if args.game_save.is_some() || saved.is_some() {
        Some(save_basis(&scene, saved.as_ref().map(|slot| slot.basis))?)
    } else {
        None
    };
    let recipe: Option<Run> = args
        .game
        .as_deref()
        .map(|file| -> Result<_> {
            let text = std::fs::read_to_string(file)
                .with_context(|| format!("reading {}", file.display()))?;
            ron::from_str(&text).with_context(|| format!("game run {}", file.display()))
        })
        .transpose()?;
    let remaining_ms = recipe
        .as_ref()
        .map(|r| r.duration_ms)
        .or_else(|| saved.as_ref().map(|s| s.remaining_ms))
        .context("missing game run")?;
    if let Some(slot) = &saved {
        ensure!(
            slot.physics.is_some() == scene.simulates(),
            "save and scene have different physics"
        );
    }
    let (sin, cos) = f64::from(scene.start().yaw_deg).to_radians().sin_cos();
    let spawn: DVec3 = scene.start().at.into();
    let (mut player, mut held, mut peak, mut applied, physics, clock, mut terrain, mut events) =
        match saved {
            Some(s) => (
                s.player,
                s.held,
                s.peak,
                s.applied,
                s.physics,
                Some(s.clock),
                s.terrain,
                s.events,
            ),
            None => (
                Character::from_eye(spawn),
                BTreeSet::new(),
                spawn.y,
                0,
                None,
                None,
                Default::default(),
                BTreeMap::new(),
            ),
        };
    let simulated = scene.simulates();
    let mut game = GameLoop::start_with(&mut scene, TimePolicy::default(), |scene, sim| {
        if !terrain.is_empty() {
            scene.restore_session_edits(&terrain)?;
        }
        if let Some(physics) = physics {
            physics.restore(&mut sim.sim.world)?;
        }
        Ok(())
    })?;
    if !simulated && !terrain.is_empty() {
        game.scene().restore_session_edits(&terrain)?;
    }
    if !terrain.is_empty() {
        let r = game.scene().voxels()?.read(|l| l.residency());
        println!(
            "Game restored voxel terrain: {} file bytes, {} payload bytes read, {} clean bytes",
            r.file_bytes, r.payload_read_bytes, r.clean_bytes
        );
    }
    let authored_bodies = game.scene().snapshot().map_or(0, |s| s.bodies.len());
    let (mut collision, gravity) = game.scene().character_world()?;
    if let Some(clock) = clock {
        game.restore_clock(clock)?;
        println!(
            "Game restored tick {}, player eye {:?}, vertical speed {:.6} m/s",
            game.tick(),
            player.eye(),
            player.vertical_speed
        );
    } else {
        player.grounded = voxel_sim::character::sweep_box(
            &mut collision,
            player.centre_m,
            player.half_m,
            -DVec3::Y * f64::from(voxel_sim::VOXEL_M),
        )?
        .is_some_and(|h| h.normal[1] > 0 && h.fraction <= 1e-6);
    }
    ensure!(
        events.keys().all(|tick| *tick > game.tick()),
        "invalid saved world action tick"
    );
    if let Some(recipe) = recipe {
        for event in recipe.world {
            ensure!(
                event.tick > game.tick(),
                "world actions must target a future tick"
            );
            event.action.validate(game.scene())?;
            events.entry(event.tick).or_default().push(event.action);
        }
        ensure!(recipe.duration_ms > 0, "game duration must be positive");
        for input in recipe.input {
            ensure!(
                walking_action(input.action),
                "the walking game does not use {:?}",
                input.action
            );
            game.command_at(input.tick, input)?;
        }
    }
    let play_voxels = game.scene().voxels()?;
    let mut clean_revision = play_voxels.revision();
    let track_edits = !terrain.is_empty()
        || events
            .values()
            .flatten()
            .any(|a| matches!(a, WorldAction::Dig { .. } | WorldAction::Fill { .. }));
    let mut spill_anchor = player.centre_m;
    let mut frames = 0u64;
    let mut shed = 0u128;
    let run_ms = args.game_for_ms.unwrap_or(remaining_ms);
    let length = u64::from(run_ms) * 1_000_000;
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
                if let Some(actions) = events.remove(&tick.number) {
                    for action in actions {
                        action.apply(scene, &mut player, &mut collision)?;
                    }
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
                if track_edits && (player.centre_m - spill_anchor).abs().max_element() >= 256. {
                    spill_anchor = player.centre_m;
                    if play_voxels.revision() != clean_revision
                        && !play_voxels.read(|l| l.is_empty())
                    {
                        terrain = scene.spill_session_edits(&terrain)?;
                        clean_revision = play_voxels.revision();
                    }
                }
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
    if let Some(path) = &args.game_save {
        game.scene().edit_storage_status()?;
        let physics = if game.scene().simulates() {
            let (send, recv) = std::sync::mpsc::channel();
            game.scene().act(move |world| {
                let _ = send.send(RigidCheckpoint::capture(world));
            })?;
            let physics = recv.recv().context("simulation stopped during save")??;
            ensure!(
                physics.body_count() == authored_bodies,
                "walking save v1 cannot store a changed body roster"
            );
            Some(physics)
        } else {
            None
        };
        let slot = Slot {
            scene: args.scene.clone(),
            recovered: false,
            basis: basis.unwrap(),
            remaining_ms: remaining_ms.saturating_sub(run_ms),
            player,
            held,
            peak,
            applied,
            clock: game.clock()?,
            physics,
            terrain: game.scene().capture_session_edits(Some(&terrain))?,
            events,
        };
        slot.write(path)?;
        println!("Game saved at tick {} to {}", game.tick(), path.display());
    }
    game.scene().edit_storage_status()?;
    game.stop()?;
    Ok(())
}
