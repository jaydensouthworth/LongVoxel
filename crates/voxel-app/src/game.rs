//! A headless walking game host. Inputs name gameplay actions and simulation ticks.
use anyhow::{ensure, Context, Result};
use glam::DVec3;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, fs::File, io::Read, path::Path, time::Duration};
use voxel_scene::{
    game::{GameClock, GameLoop, TimePolicy},
    input::Action,
    Scene,
};
use voxel_sim::{character::Character, physics::RigidCheckpoint};

const MAGIC: &[u8; 8] = b"LVWALKS\0";
const VERSION: u32 = 1;
const HEADER: usize = 20;
const MAX_SLOT: usize = 64 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Slot {
    pub(super) scene: String,
    basis: u64,
    remaining_ms: u32,
    player: Character,
    held: BTreeSet<Action>,
    peak: f64,
    applied: u64,
    clock: GameClock<Input>,
    physics: Option<RigidCheckpoint>,
}

impl Slot {
    pub(super) fn load(path: &Path) -> Result<Self> {
        Self::read(path).with_context(|| format!("loading game slot {}", path.display()))
    }

    fn read(path: &Path) -> Result<Self> {
        let mut bytes = Vec::new();
        File::open(path)?
            .take(MAX_SLOT as u64 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= MAX_SLOT, "game slot exceeds 64 MiB");
        ensure!(
            bytes.len() >= HEADER && &bytes[..8] == MAGIC,
            "unrecognized game slot"
        );
        let version = u32::from_le_bytes(bytes[8..12].try_into()?);
        ensure!(
            version == VERSION,
            "unsupported walking save version {version}"
        );
        let body = &bytes[HEADER..];
        let mut h = voxel_scene::key::KeyHasher::new();
        h.bytes(body);
        ensure!(
            h.finish().to_le_bytes() == bytes[12..20],
            "game slot checksum mismatch"
        );
        let slot: Self = ron::de::from_bytes(body)?;
        let player = &slot.player;
        ensure!(
            player.centre_m.is_finite()
                && player.half_m.is_finite()
                && player.half_m.min_element() > 0.
                && player.max_step_m.is_finite()
                && player.max_step_m >= 0.
                && player.vertical_speed.is_finite()
                && slot.peak.is_finite(),
            "invalid saved character state"
        );
        ensure!(
            slot.held.iter().copied().all(walking_action)
                && slot
                    .clock
                    .pending()
                    .all(|(tick, input)| tick == input.tick && walking_action(input.action)),
            "invalid saved walking input"
        );
        Ok(slot)
    }

    fn write(&self, path: &Path) -> Result<()> {
        // Protect authored files and run recipes when the same path is given.
        match File::open(path) {
            Ok(mut file) => {
                let mut magic = [0; 8];
                ensure!(
                    file.read_exact(&mut magic).is_ok() && &magic == MAGIC,
                    "destination {} already contains another kind of file",
                    path.display()
                );
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let body = ron::to_string(self)?;
        ensure!(body.len() <= MAX_SLOT - HEADER, "game slot exceeds 64 MiB");
        let mut h = voxel_scene::key::KeyHasher::new();
        h.bytes(body.as_bytes());
        let mut bytes = Vec::with_capacity(HEADER + body.len());
        bytes.extend_from_slice(MAGIC);
        bytes.extend_from_slice(&VERSION.to_le_bytes());
        bytes.extend_from_slice(&h.finish().to_le_bytes());
        bytes.extend_from_slice(body.as_bytes());
        voxel_scene::write::write_checkpoint(path, &bytes)
    }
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
fn save_basis(scene: &Scene) -> Result<u64> {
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
    scene.game_save_basis()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Run {
    duration_ms: u32,
    #[serde(default)]
    input: Vec<Input>,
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
        Some(save_basis(&scene)?)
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
            Some(slot.basis) == basis,
            "save and authored scene differ, including layers, models or overrides"
        );
        ensure!(
            slot.physics.is_some() == scene.simulates(),
            "save and scene have different physics"
        );
    }
    let (sin, cos) = f64::from(scene.start().yaw_deg).to_radians().sin_cos();
    let spawn: DVec3 = scene.start().at.into();
    let (mut player, mut held, mut peak, mut applied, physics, clock) = match saved {
        Some(s) => (
            s.player,
            s.held,
            s.peak,
            s.applied,
            s.physics,
            Some(s.clock),
        ),
        None => (
            Character::from_eye(spawn),
            BTreeSet::new(),
            spawn.y,
            0,
            None,
            None,
        ),
    };
    let mut game = GameLoop::start_with(&mut scene, TimePolicy::default(), |_, sim| {
        if let Some(physics) = physics {
            physics.restore(&mut sim.sim.world)?;
        }
        Ok(())
    })?;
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
    if let Some(recipe) = recipe {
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
    if let Some(path) = &args.game_save {
        game.scene().edit_storage_status()?;
        ensure!(
            game.scene().voxels()?.read(|layer| layer.is_empty()),
            "walking save v1 cannot store session voxel edits"
        );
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
            basis: basis.unwrap(),
            remaining_ms: remaining_ms.saturating_sub(run_ms),
            player,
            held,
            peak,
            applied,
            clock: game.clock()?,
            physics,
        };
        slot.write(path)?;
        println!("Game saved at tick {} to {}", game.tick(), path.display());
    }
    game.stop()?;
    Ok(())
}
