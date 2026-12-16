# Build your first microvoxel game with LongVoxel

Start with a yard you can walk in and a floor you can dig through. The starter makes a new project by copying two bundled scenes. It leaves the originals alone. This is a native Rust/Vulkan starting point, not a browser template.

## Run it

From the LongVoxel repository root, with the [build prerequisites](../../README.md#get-in) installed:

```sh
cargo build --locked --release -p voxel-app --bin voxel
sh examples/first-microvoxel-game/new-project.sh ./my-first-voxel-game
target/release/voxel --view --scene my-first-voxel-game/scenes/yard/yard.scene.ron
```

Use a directory that doesn't already exist. Click the window to capture the mouse. Press **F6** to walk and use **WASD**. Look at the turf and press **F** to dig, **T** to place stone, or **Y** to pour water. These are the viewer's built-in tools. Those edits are for the live session. To make permanent scene edits, launch the same file with `--edit`.

## Change these three files

| File in your new project | First change to try |
| --- | --- |
| `project.ron` | Give the project a name. Add an `input` map to [change the default controls](../../docs/editor.md#gameplay-controls). |
| `scenes/yard/yard.scene.ron` | Move the lamp by editing the lantern post's `Transform`. The lamp is its child. |
| `scenes/walk-course/excavation.run.ron` | Find the first `Dig` and change its low Y from `-8` to `-12`. That cuts four more 6.25 cm cells down. |

## Check the terrain without a GPU

```sh
target/release/voxel \
  --scene my-first-voxel-game/scenes/walk-course/walk-course.scene.ron \
  --game my-first-voxel-game/scenes/walk-course/excavation.run.ron
```

The replay digs a pit, builds a distant platform, visits it, and returns. Look for the `Game finished` line and the player eye position. In the stock replay the eye settles at about 1.125 m after returning to the pit. Run it again after deepening the pit. This command runs the simulation without opening a window; building the binary still needs `glslc`.

When you're ready to add a mechanic of your own, start with the [native game host](../../crates/voxel-app/src/runtime.rs) and the [fixed-tick game loop](../../docs/game-loop.md). Keep the rules in your game. Keep the land, physics, and windows in the engine.
