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

A slot checks its version, payload checksum and authored scene fingerprint. The fingerprint includes effective entity and definition rows, pack fingerprints, file-backed models, authored voxel edit indices and physical definitions. Walking saves use a stable compatibility key for world sampling and simulation. A lossless renderer storage change can rebuild the tree cache while the walking host resumes the same checkpoint. The host accepts the two historical v1 fingerprints written by `eeba886` and `d40e3de` only when the entire authored scene matches their respective checks. Saving again writes the canonical key used by `eeba886`. Incompatible changes to world queries, collision or solver behavior require a new compatibility key or an explicit migration. Keep compatible game code, project data and scene overrides for deterministic continuation. Each v1 checkpoint has a 64 MiB limit. Its primary file retains the original v1 format and can be copied or read on its own.

After a second distinct save, `course.lvsave.previous` holds the preceding verified checkpoint. Saving identical state preserves that history. Both files may be moved together while retaining the slot's filename. When appending the suffix would exceed 255 bytes, the recovery filename uses a hash and its header retains the full owner name. A healthy primary opens on its own. If it is missing or its v1 checksum fails, the host verifies the recovery generation, prints the filename and reason to stderr, and resumes from the older tick. Use `--game-load /tmp/course.lvsave --game-for-ms 0 --game-save /tmp/course.lvsave` to restore the recovered checkpoint to its primary path. The good recovery copy stays in place through that save. An unsupported file version, unrecognized file or incompatible scene produces an error.

On Unix, cooperating walking hosts take a shared directory lock for reading and an exclusive lock for saving. On Windows, a named mutex serializes readers and writers for the canonical save directory on the same machine. Saves in the same directory publish in lock acquisition order. Each changed save checks ownership of both filenames before writing, syncs the old primary into the recovery file, and then publishes the new primary. Each publication syncs its temporary file and renames it. On Unix it also syncs the parent directory. An interruption between publications leaves the old tick readable from both files. An interrupted process may leave a temporary `.writing` file, which recovery ignores. The first successful save creates the primary. A recovery copy becomes available when a second distinct generation is saved.

The release CLI tests on Linux resume tick-25 checkpoints produced by both historical executables. After another 87 ms, both produce the same tick-30 bytes as uninterrupted play. The tests also cover missing and checksum-damaged primaries, byte-exact continuation after recovery, independent concurrent writers, unsupported versions, unrelated destinations and 255-byte slot names. A separate process-interruption check terminated the writer immediately before the primary rename and recovered the original tick from both files. The Windows mutex was cross-compiled for x86-64. Native Windows crash recovery remains unverified.

The walking host supports scenes with static world collision and optional authored rigid bodies. Saving a changed body roster, joints, custom simulation components, rubble, gas, fluids or soft bodies requires additional state codecs. The walking game has no runtime voxel brush or entity-authoring commands. Session voxel edits are rejected. Editor Play, runtime-spawned entities, game-specific ECS resources and session edit layers need their own save integration. The regression compares complete slot bytes after both an airborne cut and a ground-contact cut across independent processes.
