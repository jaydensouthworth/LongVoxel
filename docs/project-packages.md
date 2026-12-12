# Ship a project

In the [editor](editor.md#building-a-player), open **File → Build
project** to choose scenes, set the entry, build and verify the folder.

## Command line

Build a release player and create a new folder containing a set of saved
scenes. Packaging and verification run without a window or GPU.

```sh
cargo build --release -p voxel-app --bin voxel
target/release/voxel --package builds/demo --with-player \
    --scene courier --scene waystation --entry waystation
target/release/voxel --verify-package builds/demo
builds/demo/voxel
```

Move the entire folder together. Starting the bundled player without
arguments opens its entry scene in the viewer. Pass `--scene courier --view`
to open the other scene. A saved game's own scene takes precedence when
loading it. The engine does not assume that a package contains Alpine.

- Select the project with `--project DIR`. Otherwise the tool checks the
  working directory and then the executable's location.
- Omit `--scene` to include all project scenes. Repeat it to select several.
  The entry must be in the selection. The default is the first selected
  name in sorted order.
- Omit `--with-player` for a data-only folder. With the flag, the tool
  copies its own executable. It uses the current platform, registered
  game code and system libraries. This command does no cross-compilation
  or system library installation.
- Use `--sources` for an authoring copy. This adds known VOX and OBJ
  inputs, material libraries, recipes and managed import metadata.
  Runtime builds read the compiled LVM without requesting source data.
- Repeat `--include FILE` for project-relative files opened directly
  by game code. For example, include a game input recording explicitly.

```sh
target/release/voxel --package builds/walk --with-player \
    --scene walk-course --include assets/scenes/walk-course/walk.run.ron
cd builds/walk
./voxel --game assets/scenes/walk-course/walk.run.ron --game-for-ms 417 --game-save save-slot
```

## What travels

The tool reads the project and follows the [asset index](asset-index.md)
through layers, templates, all saved places, game data, imported models,
GLBs, sound files and authored terrain. Each edit store contributes the
current index and the region files named by it. Unreferenced revisions,
world caches, unsaved previews and a live game's state stay behind.
A selected scene can include other scenes as layers. Dependencies retain
their paths and a shared file appears once.

Keep project data under the project root and reference it with relative
paths. Choose an output folder that does not exist. The tool stages
a sibling directory, opens the copied project, checks its file records
and reads the selected scenes before publishing. If the build fails,
it discards its own staging directory. Rebuild to a new directory.

The manifest `longvoxel.package.ron` records the startup choice and a
byte count and CRC32 per file. Verification catches damaged copies,
missing dependencies and paths that lead back outside the project.
It allows extra files such as local caches. Treat executable packages as
trusted code. The manifest provides no signature or authentication.
Startup reads the manifest once and leaves a full checksum scan to
`--verify-package`.

## In a tool

Call `Project::package` with a registry and `package::PackageOptions`.
Use `package::Manifest::read` for the entry scene or
`package::Manifest::verify` for the file scan and scene checks. Save
local changes first. Declare files opened by asset definitions with
`Kind::files` and by layer generators with `Registry::maker_input`.

For progress and cancellation use `Project::package_with` and
`Manifest::verify_with`. They call the supplied closure before each
scene or file, periodically during large file transfers and once before
publication. Return an error to stop. A failed or cancelled build removes
its temporary directory. The callback runs on the calling thread.

The package tests create temporary source projects, move the generated
copies, hide or modify the originals and reopen the copies. The CLI test
also starts a new player process from another working directory.

```sh
cargo test -p voxel-scene --lib tests::package
cargo test -p voxel-app --test package
```
