# Working on LongVoxel

LongVoxel is a native Rust/Vulkan microvoxel game engine. It is not a browser or JavaScript runtime.

- Building a game? Start with [the microvoxel starter](examples/first-microvoxel-game/README.md). It gives you an editable scene and a headless test that changes its terrain. Use [the game loop guide](docs/game-loop.md) and `voxel_app::runtime::Game` for custom gameplay.
- Keep game-specific rules in the game, not in the renderer. Scene files and registries describe content; `voxel-engine` owns rendering and streaming, `voxel-scene` owns the scene and file format, and `voxel-sim` owns simulation. Do not fork renderer code to add a mechanic.
- Build from the workspace root with `cargo build --locked --release -p voxel-app --bin voxel`. Shader compilation needs `glslc`. Windowed and headless rendering both need Vulkan; the `--game` simulation path runs without a window or GPU.
- Test the smallest relevant entry point first. Use `cargo test -p voxel-ecs -p voxel-scene` for scene/ECS changes and `cargo test -p voxel-app --test game_save` for the walking/checkpoint CLI. For visual changes, name the scene and match render settings when comparing. If the machine can't run a test, say which test and why.
