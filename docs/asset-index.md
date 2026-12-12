# Finding an asset's users

In the [editor](editor.md#following-asset-references), Shift+U follows the
highlighted asset and `:inputs` shows files across the project.

Run the following commands from a project directory. Pass `--project DIR`
after `--assets` to inspect another project. They run without a window or GPU.

```sh
voxel --assets
voxel --assets --scene waystation --uses template lantern
voxel --assets --file assets/scenes/yard-mesh/models/buttress.mtl
voxel --assets --uses material oak
voxel --assets --scene arcade --uses model arch
```

The first command lists the inputs for each scene under the project's
scene directory. The second finds all three lanterns, their enclosing
gates and the blue variant. The third follows a material library through
its OBJ import to the placed buttress. The fourth follows material names
in LVM headers, built-in shapes, flat terrain and registered references.
Give `--file` a project-relative or absolute path. A layer can add or
remove arbitrary definitions, so the lookup marks the whole scene.
The Arcade example shows a generated row layer and a freely placed
entrance using the same imported model. [Replacing the arch](editor.md#rows-of-models)
updates both in one undo step.

## In a tool

- `Scene::asset_index()` includes unsaved edits, disabled entities and
  resident places. Check `deferred_places` before assuming every use has
  been found.
- `Scene::plan_asset_index()` captures the current authored stack. Send
  the plan to a worker and call `run()` to include deferred places without
  changing the live scene. The plan shares the stack until its first write.
  Deferred files and source metadata are read at execution time.
- `assets::AssetIndex::read(path, registry)` loads the on-disk layers and
  all places in a separate stack. It leaves the active scene alone.
- `Project::asset_index(registry)` returns ordered scene results and a
  separate map of failures. Use `users(path)` for a project-wide lookup.
  An invalid scene leaves valid results available. Resolve failures
  before relying on a negative result.
- On an index, `affected_by(kind, name)` and `affected_by_file(path)`
  return the definitions and persistent entity IDs that can be affected.
  Definitions have separate namespaces for their kinds. The graph
  follows `Kind::refs` as well as model sets, rigs, placement rules,
  templates and their variants. A template's override may shield an
  instance from a change. Inspect the definition's direct `entities`
  for the current composed uses.
- `files` describes each input's role. `missing()` checks existence on
  demand. An absent directory is normal for an empty voxel edit layer.
  Authoring sources and metadata are optional for cooked models. Check
  `warnings` for missing definitions or broken authoring metadata.

This index is a snapshot. Rebuild it when dependencies change. Project
scans may read source files and build the place index, so run them away
from the frame loop. They inspect headers and references and leave
voxel decoding, audio playback and mesh validation to their loaders.

## Game files

The graph and [project packaging](project-packages.md) follow the files
game code declares. For example, a registered dialogue definition can
read a file relative to the layer that supplied its `file` field. A layer
generator can depend on a file relative to the project root.

```rust
reg.def::<Dialogue>().files = Some(|fields| {
    Ok(vec![("file", fields.to::<Dialogue>()?.file)])
});
reg.maker_from("game:town", make_town);
reg.maker_input("game:town", "data/streets.ron");
```

`make_town` receives the maker arguments, build context and directory of
the layer requesting it. Find the enclosing project there. Declaring an
input associates it with every scene using the maker. The packager also
accepts `--include FILE` for data read outside the asset graph.

## Mesh and audio revisions

Use `Scene::plan_media_import` for a standalone GLB or 16-bit PCM WAV.
Pass `MediaKind::Mesh` or `MediaKind::Sound`. The returned job can run on a
worker while the viewport stays active. `Scene::commit_media_import`
checks that the target still matches and returns the inverse change.
A change to the source can go through `plan_media_reimport` and the same
commit path. A broken GLB revision or removal of a required animation
clip leaves the old definition intact.

`Scene::media_file` resolves the active file relative to its defining
layer. `media_source` recovers the tracked input and fingerprint for
managed revisions. A runtime package needs the active asset. Include
`--sources` for an editable package with the input and tracking metadata.
