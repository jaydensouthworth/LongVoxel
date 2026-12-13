# Driving a game

A game can own its window, renderer and input devices and drive `voxel_scene::game::GameLoop` from its presentation clock. The loop starts a stepped Play session, reads the scene’s physics timestep and restores the authored scene at Stop. A scene without physics still runs gameplay callbacks at the configured fallback rate. The default fallback is 60 Hz.

```rust
let mut game = GameLoop::<Command>::start(&mut scene, TimePolicy::default())?;
game.command_at(12, Command::Jump)?;

// Once per presentation frame, with the elapsed wall time supplied by the host.
let frame = game.advance(elapsed, |scene, tick, commands| {
    player.update(scene, tick.dt, commands)
})?;
if let Some(snapshot) = &frame.snapshot {
    for body in &snapshot.bodies {
        renderer.draw(body.model, body.at(frame.alpha as f32));
    }
}
```

The generic command type belongs to the game. Feed controller input or resolved project actions to `command` for the next tick. Replays and networked hosts can use `command_at` for a future tick. Same-tick commands arrive in submission order. A fixed callback can change the Play scene or use `Scene::act` to enqueue work for the physics world. Physics then advances once and publishes its snapshot. `GameLoop::start_with` lets a game install ECS plugins and systems in the authored simulation before its worker starts.

Each presentation frame runs zero or more fixed ticks. The scene’s timestep stays constant. The scheduler counts wall time in integer nanoseconds with a rate resolved to 0.0001 Hz. Partitioning the same elapsed time across different frame rates produces the same simulation ticks while the host stays within its catch-up budget. `Frame::alpha` interpolates the previous and current fixed poses on intermediate frames.

The default policy allows four fixed updates per frame. A hitch executes up to that limit and reports the number of whole ticks of wall time discarded in `Frame::discarded`. The fractional remainder is retained. Simulation tick numbers stay consecutive and queued commands still execute when their tick arrives.

`set_paused(true)` freezes the clock and its interpolation phase. `step_once` consumes one tick of input and shows the resulting pose. Resuming includes only the elapsed time the host supplies after the pause. A failed callback or physics step puts the loop in `State::Failed` so a partial update cannot be replayed. Call `stop` to join the worker, discard Play changes and collect the changed voxel bounds for a renderer. Dropping the loop also restores the scene.

## Transient effects in a windowed game

During `voxel_app::runtime::Game::update`, call
`frame.burst("mist", point_m, 1.0)` after setting the camera. Define the
effect in the scene's `"effect"` table with a `burst` count. Set `soft: true`
for camera-facing particles that fade to their edges and into nearby
surfaces. Flat particles and streaks keep their usual shape.

The call returns whether the host queued the request. It skips out-of-range
sources, unknown effects, invalid positions and scales, and disabled effects.
Regular emitters draw first from the shared frame budget of 64 sources and
8,192 new particles. Schedule repeated bursts by elapsed time. A burst
creates no scene entity and has no effect on a later visit to the scene.

## Switching scenes in a windowed game

The standalone `voxel_app::runtime::Game` host keeps its window, renderer
and game object alive during travel. Store an `Option<Arrival<T>>` with
the current game state. Request travel once from `Game::update`. A worker
can prepare the next scene and a typed payload such as its controllers.

```rust
let registry = frame.scene.registry().clone();
self.arrival = Some(frame.open_scene(move || {
    let scene = Scene::read(&path, &registry, &Overrides::default())?;
    let mut next = Destination::new(scene);
    next.actors = ActorSet::Shared;
    Ok((next, destination_id))
})?);
```

Poll before using the camera or scene each frame. On success the host has
already installed the destination. Apply the new game state in the same
update so the first draw and HUD agree. On failure the old scene is still
live. Poll each receipt only until its first result.

```rust
if let Some(result) = self.arrival.as_ref().and_then(Arrival::poll) {
    self.arrival = None;
    match result {
        Ok(id) => self.active = id,
        Err(error) => self.notice = Some(error.to_string()),
    }
}
```

* Only one request may run at a time. `frame.loading()` reports generation,
  upload progress and startup. `frame.cancel_loading()` requests cancellation
  and delivers an error to the same receipt. A running generator may still
  finish offscreen. Keep its work independent of mutable campaign state.
* A new destination uses the scene's own formations. `ActorSet::Shared`
  requires an existing game actor library. It retains the library and the
  game supplies fresh instances from `Game::actors`. Use
  `ActorSet::Replace(actors)` for different models.
* An uncached destination can set `anchor` to its entry coordinates and
  `initial_bias` above one to generate a lighter first pass while streaming
  catches up. This does not move the player or the scene origin.
  A `cache_dir` is for the authored start with the default settings.
* The game owns the state it wants to take through the door. Capture any
  gameplay, clock or edit state before requesting travel. No previous scene
  is kept running after successful publication.

## Slow motion and fast-forward

Set the multiplier between frames with `game.set_time_scale(0.25)?` for
slow motion or `game.set_time_scale(4.)?` for fast-forward. Read it with
`game.time_scale()`. Only future wall time changes rate. Fixed ticks,
input order and the fractional progress of the current tick stay intact.
Use `frame.sample_seconds` to drive [animation](voxel-animation.md#changing-an-actors-motion)
at the same interpolated time as drawn bodies.

The clock stores the multiplier in millionths. The rounded value must
be positive and fit a `u32`. Call `set_paused(true)` to freeze the game.
Pause and manual stepping preserve the selected speed. Checkpoints
include the multiplier and any extra fractional digits. Older saves
load at normal speed.

Budget for the fastest mode. At 60 fixed ticks per game second, 4×
speed needs eight updates per 30 Hz presentation frame. Increase
`TimePolicy::max_steps_per_frame` to allow that work and leave room for
uneven frame intervals. A game can use `frame.discarded` to tell when
the requested speed exceeds its catch-up budget.

The course test compares all 120 fixed positions and command results
at 0.25×, 0.5×, 1×, 4× and 16×. It also checks normal speed at
30, 60, 144, 250 and 1,000 presentation frames per second.

## Save game-owned state

Use `GameLoop::start_saveable` when the game needs checkpoints. It computes the authored scene fingerprint once, before Play. A game that always starts fresh can keep using `start`. The ownership boundary is explicit. The game supplies its data, including any runtime entities it wants to restore. The engine captures the fixed clock, pause and interpolation phase, pending commands in submission order, and edits to the Play voxel layer.

```rust
use serde::{Deserialize, Serialize};
use voxel_scene::game::{Checkpoint, GameLoop, GameState, TimePolicy};

#[derive(Clone, Serialize, Deserialize)]
enum Order { Research(u32), Dispatch { fleet: u64, to: [i64; 3] } }

#[derive(Serialize, Deserialize)]
struct Campaign { fleets: Vec<u64>, technology: u32 }

impl GameState for Campaign {
    type Command = Order;
    const ID: &'static str = "studio:sector";
    const VERSION: u32 = 1;
}

// In a scene with no simulation plugins, between presentation frames.
let policy = TimePolicy::default();
let mut game = GameLoop::start_saveable(&mut scene, policy)?;
game.command_at(20, Order::Research(31))?;
let save = game.checkpoint(Campaign { fleets: vec![17], technology: 1 })?;
save.write(&path)?;
game.stop()?;

let loaded = Checkpoint::<Campaign>::load(&path)?;
let recovered = loaded.recovered;
let (mut game, campaign) = loaded.value.resume(&mut scene, policy)?;
```

- The checkpoint owns its data. A host can move a snapshot with thread-safe game data onto a worker for `write`. Serialize writes to a given slot in game order. The file layer locks generation rotation, writes a complete sibling, then atomically replaces the destination. Repeating the same save keeps the preceding distinct generation available.
- Use a unique stable game ID and a positive schema version. When advancing the version, implement `GameState::migrate` to decode older state. Keep command representations backward compatible for pending orders. Use `validate` for game rules such as rejecting orders to a missing fleet. The reader rejects a foreign game or future schema. A scene fingerprint mismatch or clock policy mismatch prevents resuming.
- `load` returns the preceding verified generation when the latest is missing or its checksum fails. Inspect `recovered` to tell the player. Terrain pages are verified when first accessed. If a later read reports `SessionVoxelRead`, stop the affected session and use `slot::Loaded::<Checkpoint<Campaign>>::previous` to try the preceding generation. A game can also inspect the scene name and clock before committing to Play.
- For long journeys, call `game.spill_terrain()?` between frames to move dirty Play voxels onto private temporary storage. Clean pages use the scene's page budget. The spill performs synchronous compression and disk I/O, so schedule it during a transition. Earlier snapshots retain their own pages and remain writable after Play stops.
- With simulation plugins, use `start_saveable_with` to register them, include their checkpoints in the game state and restore them with `resume_with`. The callback can take owned data from the state before the worker starts. The runtime checks the restored step against the saved clock. A simulation requires its own continuation data.

The [checkpoint tests](../crates/voxel-scene/tests/checkpoint.rs) exercise these operations with a space strategy campaign, a signed terrain edit at 2,000 km and a simulated scene. The walking host keeps its original file formats through the lower-level `voxel_scene::game::slot` adapter.

## Run the authored example

The headless walking game uses the character controller and the scene physics system. The authored run moves, jumps and sprints while a crate falls onto the stone floor. Each input names a one-based simulation tick, an existing gameplay action and its down or up transition. The host advances presentation time without sleeping.

```sh
cargo run -p voxel-app -- --scene walk-course --game assets/scenes/walk-course/walk.run.ron --game-fps 250
cargo test -p voxel-scene --test game_loop
cargo test --release -p voxel-scene --test game_loop measure_game_frames -- --ignored --nocapture
```

The `--game-fps` option changes the host cadence. Runs at 30, 60, 144, 250 and 1,000 Hz take the same 120 physics steps over two seconds. The regression test compares the falling body’s position and the game system’s command history on every tick. It also samples interpolated body poses between ticks.

## Save and resume the walking game

The example walking game can checkpoint between presentation frames. This saves the live character and rigid-body simulation to a separate slot. The first command stops 417 ms into the two-second course, while the player is jumping and the crate is falling. The second opens the slot in a fresh process and finishes the remaining time at another presentation rate.

```sh
cargo run -p voxel-app -- --scene walk-course --game assets/scenes/walk-course/walk.run.ron --game-for-ms 417 --game-save /tmp/course.lvsave
cargo run -p voxel-app -- --game-load /tmp/course.lvsave --game-fps 144
cargo test --release -p voxel-app --test game_save
```

Use `--game-for-ms` to control how many milliseconds this launch advances. Zero inspects the restored state. `--game-save` can replace the same slot after another segment. The slot remembers the scene argument, the unspent duration and all future inputs. Open it from the same project, or pass `--scene` to locate a moved copy. To submit more actions after loading, also supply a new `--game` recipe. Its duration belongs to this launch and its input ticks are absolute, greater than the restored tick. Already queued inputs execute first at a shared tick.

Version 1 stores the player's world position, collision dimensions, step height, jump velocity, grounded state, held actions and run counters. The fixed clock retains its fractional phase and queued commands. Authored rigid bodies retain stable scene IDs, previous and current poses, linear and angular velocities, sleep and immersion state, and solver contact impulses. Restore installs these values before the worker starts. Load time is independent of elapsed play time.

A slot checks its version, payload checksum and authored scene fingerprint. The fingerprint includes effective entity and definition rows, pack fingerprints, file-backed models, authored voxel edit indices and physical definitions. Walking saves use a stable compatibility key for world sampling and simulation. A lossless renderer storage change can rebuild the tree cache while the walking host resumes the same checkpoint. The host recognizes v1 checkpoints from `eeba886` and `d40e3de`, and core-only checkpoints from the Alpine update in `4e34b78`. For scenes fully described by core code, the installed Alpine pack contributes its original compatibility stamp so further Alpine updates preserve those checkpoints. Declared pack dependencies, external code or unopened places retain the live pack checks. All candidates still check the authored content and physics. Resaving a recovered core-only checkpoint writes the canonical key used by `eeba886`. Incompatible changes to world queries, collision or solver behavior require a new compatibility key or an explicit migration. Keep compatible game code, project data and scene overrides for deterministic continuation. Each v1 checkpoint has a 64 MiB limit. Its primary file retains the original v1 format and can be copied or read on its own.

After a second distinct save, `course.lvsave.previous` holds the preceding verified checkpoint. Saving identical state preserves that history. Both files may be moved together while retaining the slot's filename. When appending the suffix would exceed 255 bytes, the recovery filename uses a hash and its header retains the full owner name. A healthy primary opens on its own. If it is missing or its v1 checksum fails, the host verifies the recovery generation, prints the filename and reason to stderr, and resumes from the older tick. Use `--game-load /tmp/course.lvsave --game-for-ms 0 --game-save /tmp/course.lvsave` to restore the recovered checkpoint to its primary path. The good recovery copy stays in place through that save. An unsupported file version, unrecognized file or incompatible scene produces an error.

On Unix, cooperating walking hosts take a shared directory lock for reading and an exclusive lock for saving. On Windows, a named mutex serializes readers and writers for the canonical save directory on the same machine. Saves in the same directory publish in lock acquisition order. Each changed save checks ownership of both filenames before writing, syncs the old primary into the recovery file, and then publishes the new primary. Each publication syncs its temporary file and renames it. On Unix it also syncs the parent directory. An interruption between publications leaves the old tick readable from both files. An interrupted process may leave a temporary `.writing` file, which recovery ignores. The first successful save creates the primary. A recovery copy becomes available when a second distinct generation is saved.

The release CLI tests on Linux resume tick-25 checkpoints produced by both historical executables. After another 87 ms, both produce the same tick-30 bytes as uninterrupted play. The tests also cover missing and checksum-damaged primaries, byte-exact continuation after recovery, independent concurrent writers, unsupported versions, unrelated destinations and 255-byte slot names. A separate process-interruption check terminated the writer immediately before the primary rename and recovered the original tick from both files. The Windows mutex was cross-compiled for x86-64. Native Windows crash recovery remains unverified.

The walking host supports scenes with static world collision and optional authored rigid bodies. Saving a changed body roster, joints, custom simulation components, rubble, gas, fluids or soft bodies requires additional state codecs. The walking host also saves its Play voxel layer. Runtime-spawned entities and game-specific ECS resources still need their own codecs. The regression compares complete slot bytes after both an airborne cut and a ground-contact cut across independent processes.

## Dig, fill and return to an edited world

The excavation run digs a half-metre pit under the player, builds a stone platform 100 km west, visits it, then returns. Save at 1,000 ms to stop on the platform. The second process finishes at the bottom of the original pit.

```sh
cargo run --release -p voxel-app -- --scene walk-course --game assets/scenes/walk-course/excavation.run.ron --game-for-ms 1000 --game-save /tmp/excavation.lvsave
cargo run --release -p voxel-app -- --game-load /tmp/excavation.lvsave --game-fps 144 --game-save /tmp/excavation.lvsave
```

A recipe's optional `world` list contains ticked actions. `Dig(lo, hi)` and `Fill(lo, hi, material)` take half-open boxes of signed integer voxel coordinates. The limit is 65,536 cells per action. Fill names a scene material. `Travel(eye_m)` sets the player eye position in world metres, clears vertical speed, and lets the controller settle against the destination. `Inspect(cell)` prints the material and the session page counters. The example file shows the RON field names and takes the player across negative X. At each fixed tick the host applies world actions in submission order, invalidates affected collision cells, then moves the character. Future actions survive saving and resuming.

Checkpoints containing terrain or pending world actions use v2. Movement-only checkpoints retain their exact v1 representation. One v2 file contains a checksummed RON manifest followed by independently compressed 16 m edit blocks grouped by 256 m region. It preserves explicit air, material names, exact masks, analytic shapes and their ordering. Opening reads the manifest and pins one file handle. Coarse chunk summaries and shapes stay resident. Sampling exact cells reads and verifies the corresponding blocks under the scene's clean-page budget. An untouched remote block adds zero payload I/O on open. Saving streams referenced compressed blocks into the new primary and previous generation. This can read cold compressed bytes during publication.

After moving 256 m along any axis from the last spill position, the walking host spills dirty edits. Changed regions are encoded into private temporary storage and installed as clean, bounded pages only after the captured Play revision still matches. Unchanged compressed pages retain their original backing. Private spill directories follow the authored snapshot lifecycle and release on drop. A crash can leave temporary spill directories. Unavailable storage reports a failure before replacing the live layer. Spill and explicit save execute synchronously. Authored scene and region files are separate from all runtime writes.

A missing primary or damaged manifest recovers the previous generation. A compressed block discovered damaged on first use causes the walking host to restart from the previous checkpoint and report the reason. `--game-load-previous PATH` opens the previous generation directly. Restoration installs edits on a fresh Play layer before advancing physics. Stopping Play restores the authored source. Native editor projects can use `Scene::capture_session_edits` and `Scene::restore_session_edits` with the same layer, while the interactive editor's own runtime checkpoint controls remain separate work.


On the release walking course, the remote checkpoint occupied 3,636 bytes, including 521 compressed voxel payload bytes. Reopening read zero payload bytes. The first exact sample on the remote platform read 50 bytes. The player eye settled at 2.125 m there and at 1.125 m on return to the excavated floor. In a separate 128-region fixture, a 24,394-byte checkpoint opened with zero payload reads and its first exact query read one 28-byte block out of 3,584 compressed bytes. These are file I/O and collision checks from the headless runtime.
