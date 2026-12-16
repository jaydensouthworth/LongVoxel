# LongVoxel

The mountain on the horizon is ground you can walk on. Fly there. Land in the grass. Cut a ditch and watch the water find it.

LongVoxel's a Rust and Vulkan game engine for large, editable microvoxel worlds. It draws the land, runs the physics, and gives you an editor to change both. The game decides what lives there.

**LongVoxel's a work in progress.** The scenes run today. The engine and tools are still changing, and the full-quality frame-rate target is still open. [See what's left.](TODO.md)

> [!NOTE]
> ***LongVoxel is a personal project after inspiration from an IRL friend. It is coded mostly with AI/LLM assistance and docs are incomplete/reflect the nature of a personal project.***

## Showcase

Alpine from the snowline down. Nacre from the editor.

![Above the trees: a snowy ridge overlooks the Alpine valley and distant peaks](docs/showcase/alpine-snowline.jpg)

<p align="center">
  <a href="docs/showcase/editor-quayside.jpg"><img src="docs/showcase/editor-quayside.jpg" width="32%" alt="The port of Nacre in the LongVoxel editor, with rooftops stretching to the horizon"></a>
  <a href="docs/showcase/alpine-shore.jpg"><img src="docs/showcase/alpine-shore.jpg" width="32%" alt="Sandy lake shore with shallow blue water and pines"></a>
  <a href="docs/showcase/alpine-rain.jpg"><img src="docs/showcase/alpine-rain.jpg" width="32%" alt="Rain streaking through a pine stand"></a>
</p>

[See the full Alpine valley.](docs/showcase/alpine-valley.jpg)

## Get in

**Build notes are a work in progress.** LongVoxel builds with Rust and Cargo. You'll need `glslc` from Shaderc to compile the shaders, and a working Vulkan 1.3 driver and loader to run it. The checked-in Cargo config targets x86-64-v3 today; other CPUs and operating systems may need build changes.

```sh
git clone https://github.com/jaydensouthworth/LongVoxel.git
cd LongVoxel
cargo build --release -p voxel-app --bin voxel
target/release/voxel --view --scene alpine
```

If you use Nix on x86-64 Linux, [`nix develop`](flake.nix) supplies the native tools and libraries.

**WASD** flies. **F6** puts you on foot. The first Alpine run builds a world cache. Give the streamer a moment to bring in the fine ground.

| Open this | See this |
| --- | --- |
| `--view --scene alpine` | A range of mountains, lakes, and forest. Fly from the long view down to the trees. |
| `--edit --scene waystation` | The editor. Three gates share a lantern template. One lantern's blue. Another burns brighter. |
| `--view --scene yard` | A small physics scene with a pond, a spring, and a crate that hangs. |
| `--view --scene ridgeline64 --formation-demo` | 65,536 voxel walkers on forested ground. **F4** shows the formation controls. |
| `--view --scene footsteps` | A skinned GLB fox. The footfalls come from animation markers. |
| `--view --scene night-mine --hud` | A rail line, a white pump bulkhead, and lights that have to reach through the dark. |

Pass the flags to `target/release/voxel`. Open [the scene files](assets/scenes) to see how they're made. To take a still without a window, run `target/release/voxel --scene yard --frames 1 --out yard.png`. The still needs Vulkan too.

## The land

**Trace the voxels.** Vulkan compute shaders walk a sparse tree. A split makes a 4 × 4 × 4 grid. An occupancy mask marks the cells that exist. The streamer fills in fine ground near the camera and gives back detail as you leave. The near window can resolve 6.25 cm cells in Alpine. The far window keeps the range in sight. Both follow the camera through the same world coordinates.

The renderer can trace every pixel or trace a fraction and rebuild the picture from recent frames. It caches surface lighting and draws sun, sky, local lights, water, and clouds. Moving bodies and actors can cast shadows on the land. [Start at the trace shader](crates/voxel-engine/shaders/trace.comp) or read how [moving point-light shadows](docs/terrain-point-shadows.md) are tested.

**Give the ground weight.** A body collides with solid voxels, even when the camera's nowhere near it. Cut a piece loose and it can fall. Let the rubble settle and it can become ground again. Small flows move cell by cell. Rivers and floods can run as shallow-water sheets over the terrain. Smoke and dust spread through a separate gas grid. The simulation runs on a fixed clock. A long draw doesn't make the physics step longer.

## Build a place

> [!NOTE]
> **The editor's a work in progress.** You can build and play a scene today, but the tools still have rough edges. Keep a copy of scenes you care about.

[![Working on a striped mooring post in Nacre, with the material picker and asset browser open](docs/showcase/editor-materials.jpg)](docs/showcase/editor-materials.jpg)

*At the quay in Nacre. The material picker is open on the right.*

Open [the editor](docs/editor.md). The hierarchy, inspector, and asset browser sit around the live scene. There's a mouse when you want it and Vim-style keys when you don't. Press **/** to find a thing, **F** to frame it, or **:** to run a command. Sculpt and paint voxels. Capture a section as a stamp. Place a model and reimport it when the source changes. Keep a reusable gate as a [linked template](docs/entity-templates.md); give one copy a different lamp.

The scene lives on disk. Read the RON layers from weakest to strongest: base terrain first, then what's placed on it and what's cut into it. A game registers its own generators and component types. An authored slope can sit over procedural terrain. A place can load its layers as you approach. Large voxel edits have their own region files; the text needn't spell out every cell.

Press **F5** to play. Inspect the live scene, pause it, and step it one tick at a time. Stop and you're back at the authored scene. Find what uses an asset before you change it with [the asset index](docs/asset-index.md).

## Put people in it

Pose rigid voxel rigs or [skinned GLB meshes](docs/mesh-actors.md). Blend clips, take motion from the root, and fire events at named [animation markers](docs/voxel-animation.md). The same marker can drive [a footstep or another spatial sound](docs/audio.md). The GLB loader covers a defined subset: embedded buffers and opaque materials, no textures or morph targets.

Author a [formation](docs/formations.md) as a group. In Play, each walker has its own entity and can take its own orders. [Ground navigation](docs/navigation.md) reads the collision world. A route over a bridge isn't a route under it. The large crowd scenes are patrol and rendering tests. They aren't a claim about the cost of a full battle.

## Make a game

[Build your first microvoxel game](examples/first-microvoxel-game/README.md). Start with a yard you can walk in and dig up. Copy it into your own project and change the scene without touching the engine.

Link [the app host](crates/voxel-app/src/runtime.rs) and supply a registry, an entry scene, and your game code. The host keeps the window and renderer alive while it prepares the next scene. Bring your own host if you want. The [fixed-tick game loop](docs/game-loop.md) works from your clock and takes commands by tick. It can pause, step, and change speed. A checkpoint can keep the clock, queued commands, and Play terrain edits. Your game supplies the state it owns.

[Package a project](docs/project-packages.md) from the editor or the command line. Pick the entry scene. The packer follows its scene and asset dependencies. It can bundle the current native player and verify the finished folder.

```sh
target/release/voxel --package builds/demo --with-player --scene waystation
target/release/voxel --verify-package builds/demo
```

## Where the code lives

| Crate | Its job |
| --- | --- |
| [`voxel-engine`](crates/voxel-engine) | Sparse trees, streaming, Vulkan, lighting, and drawing. |
| [`voxel-terrain`](crates/voxel-terrain) | Terrain tools for slopes, drainage, catchments, districts, and networks. |
| [`voxel-scene`](crates/voxel-scene) | Scene layers, assets, templates, edits, and Play sessions. |
| [`voxel-ecs`](crates/voxel-ecs) | Entities, components, persistent IDs, and system order. |
| [`voxel-sim`](crates/voxel-sim) | Collision, joints, soft bodies, rubble, liquids, gas, and ground movement. |
| [`voxel-audio`](crates/voxel-audio) | Spatial emitters and a stereo mixer. |
| [`voxel-app`](crates/voxel-app) | The viewer, the editor, and the native game host. |
| [`alpine`](crates/alpine) | The sample world's generator and placement rules. |

## Run the numbers

Start with `cargo test -p voxel-ecs -p voxel-scene`. The scene tests don't need a GPU. Compiling their dependencies still needs `glslc`.

```sh
target/release/voxel --view --scene alpine --bench 30
```

Time the same flight at the same resolution and trace rate. Report the 1% low, not just the average. The [measurement kit](tools/measure/README.md) has runs for motion, streaming lag, shadows, and the slow frames. The target is **250 FPS at the 1% low at 1440p with the best picture**. Adaptive runs can clear it. That's not the same as tracing every pixel, and the [performance ledger](TODO.md#standing-goals-of-the-engine-not-yet-met) keeps those results separate.
