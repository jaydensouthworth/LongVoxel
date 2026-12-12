# Linked entity templates

Run `voxel --view --scene waystation` to see three gates using the same
lantern. Each gate has its own position and rotation. The second is a
blue variant. The first has a brighter light. The
[scene](../assets/scenes/waystation/waystation.scene.ron) supplies all the
models, materials and placement layers.

## Author a template

1. Put a group of entities in a `role: Layer` file. Give each member a
   stable local ID. Put shared assets in the scene or its dependencies.
   A parentless member attaches to the instance root. Within the file,
   parents and component references can name local IDs. A component
   reference to a scene entity outside the group keeps its original ID.
2. Add a named definition under `"template"` in the scene's `defs`.
   Its `file` is relative to the file supplying that field.
3. Add an entity with `from` set to that name. Give it a transform and
   optionally a parent and components of its own. A template file can
   itself include instances, as in [the arch](../assets/scenes/waystation/arch.layer.ron).

```ron
defs: {
    "template": {
        "lantern": (file: "lantern.layer.ron"),
        "gate": (file: "arch.layer.ron"),
    },
},
entities: [
    (id: "first", from: "gate", parts: {"Transform": (at: (26, 8, 32))}),
],
over: (entities: {
    "first/lamp/light": (name: Some("Entrance"), parts: {"Light": (intensity: 17.0)}),
}),
```

The instance owns `first/lamp/light` even if you change the light's parent.
Its ID survives save, reload and reordering. Renaming a local ID changes
that identity. Put a shared variation in another layer inheriting the
original with `layers: [File("arch.layer.ron")]`. Use local names in that
layer's overrides, as in [the blue gate](../assets/scenes/waystation/blue.layer.ron).
Per-instance overrides take precedence over the variant. Unchanged fields
still follow the shared template.

## Runtime and authoring API

- `Scene::template_entities` resolves a template's members with local IDs.
  `Scene::instantiate` prepares a change and a new stable root ID. Apply the
  change with `Scene::apply` and keep its inverse for undo. A game can use
  `Scene::spawn` with `Record::instance_of` for a session-only instance.
- `Stage::template_member` gives the owning instance, relative name and
  source file. Members are normal entities for inspection, transforms,
  lighting, picking and game queries. Edits to inherited fields write
  sparse overrides. Apply `Change::Set` with `value: None` to clear a
  field in the active layer. Registered components with local references need an
  entity remapping hook to instantiate or duplicate them.
- Duplicate a branch to preserve its links and overrides. Duplicating a
  nested instance on its own keeps the nested template and bakes the
  enclosing variant's differences into overrides. Deleting an inherited
  member switches it off. Deleting a locally authored instance releases its
  members. Saving writes the link and overrides and leaves source files alone.
- `Scene::reload_templates` explicitly reads the sources again outside Play.
  Validation failures keep the last good scene. Unrelated edits use the
  previous source snapshot. A place that has streamed out defers member
  overrides until the place becomes resident again.

Files must be entity layers. Cycles, missing links, duplicate members and
unresolved local parents fail validation. A template can use other entity
files through `File` layers or inherit a registered prefab with a
`Template("name")` layer. Define data shared between projects in a
scene dependency.

## Capture, reset and unpack

Use these operations outside the frame loop. Saving a new source writes
one file immediately. Apply the returned registration in the same layer
and keep its inverse for undo. Save the scene to persist the definition.

```rust
let (path, register) = scene.export_template(selected, "entrance")?;
let undo_registration = scene.apply(register)?;
let (add, instance) = scene.instantiate("entrance", None, transform)?;
let undo_add = scene.apply(add)?;
```

The new file is `templates/entrance.layer.ron` beside the active layer.
The export refuses to overwrite an existing file. Undoing registration
leaves the file available to other scenes. The selection stays as it was.
The snapshot uses the selected root as its origin, including its rotation
and scale in the placement you supply when instantiating. Each selected
descendant keeps its local transform. Existing links and variants in this
hierarchy become ordinary records in the new source. Internal component
references follow the new instance. References outside the hierarchy
keep pointing to the same scene IDs. The copy includes the current
composed authored values, so finish any preview drags before exporting.

- `scene.apply(scene.reset_template_overrides(id)?)` clears local changes
  on one member. Give it the authored instance root to reset all inherited
  members, including those parented elsewhere. The root keeps its placement.
  Other layers and live values stay in effect.
- `scene.apply(scene.unpack_instance(instance)?)` detaches a complete link
  in its defining layer. This bakes its variants, nested links and local
  changes into ordinary records, retaining all IDs, parents and references.
  Stronger layers and live poses stay separate. An unpacked gate no longer
  changes when the original lamp template is reloaded.

Each operation has one inverse. Both may recompose the scene. Source
replacement and automatic file watching are separate from these operations.

## Named variants and shared changes

`Scene::template_diff(id)` reports the owning prefab, its files and the
active write layer's changes. A root, a nested lamp and a member moved
outside its original hierarchy all resolve to the same owner. A diff
includes an inherited and local value for every changed field. Added and
removed components revert as a whole. To discard one row, apply
`scene.revert_template_change(row.id, &row.key)?`.

```rust
let (file, switch) = scene.template_variant(selected, "evening")?;
let undo = scene.apply(switch)?;
```

This writes a new layer with `layers: [Template("gate")]` if the selected
instance uses the gate prefab. It carries the local member edits. Apply
the change to register the variant and switch the selected instance in
its defining layer. The root keeps its placement, ID and name. The
variant inherits future changes to the named gate, including a new source
file or a shared patch. Existing `File("arch.layer.ron")` variants keep
following the file they reference.

```rust
let (patch, share) = scene.share_template_changes(selected)?;
let undo = scene.apply(share)?;
```

Sharing writes a new patch under `templates/` and points the scene's
prefab definition to it. Definitions accept an ordered `patches` array of
layer paths relative to the file that sets that array. In Rust, construct
a definition with `Template::new(file)` for an empty list. Direct
instances, nested instances and named variants in this scene receive
the new values. Existing instance overrides still win. Where a weaker
scene layer already customized this instance, sharing retains the local
fields needed to preserve its appearance.

Both operations leave the source files intact. Save the edited layer to
persist the registration. Undo restores the previous link and overrides.
New asset files stay on disk for redo. The dependency index, Save As and
packages include the referenced files. Branches with a member detached
from the instance hierarchy need their parent repaired before promotion.

The automated tests cover nested parent and component references, changing
the base definition, cycles, undo across saves, stronger and weaker layers,
and opening a packaged copy after moving the original project.

## Large-scene check

The CPU test duplicates the first gate with its overridden nested lamp,
moves it and undoes the move, then undoes the copy. Each copy adds 14
entities. It verifies entity and light counts after each round. The
second command also removes and restores a gate half way through the
scene. Run these with the optimized test profile.

```sh
LV_TEMPLATE_ROUNDS=200 cargo test -p voxel-scene --test templates time_instance_history -- --ignored --nocapture
LV_TEMPLATE_LINKED=1 LV_TEMPLATE_ROOTS=7140 LV_TEMPLATE_ROUNDS=200 cargo test -p voxel-scene --test templates time_instance_history -- --ignored --nocapture
```

In the first test the original rebuild path took 335 ms median to copy
and 334 ms median to undo, measured over ten rounds. After keeping
generated rows adjacent to their owner and updating only affected
components, the measurements below include 200 rounds after two warmups.
The linked scene has 7,143 gates, each with an individually overridden
light, and two other entities. Times exclude rendering and presentation.

| Operation | 100,000 unrelated transforms, p99 ms | 100,004 entities in the linked scene, p99 ms |
| --- | ---: | ---: |
| Prepare the copy | 0.013 | 0.090 |
| Apply the copy | 0.163 | 0.281 |
| Move and undo | 0.148 | 0.196 |
| Undo the copy | 0.026 | 0.087 |
| Remove the middle gate | — | 1.712 |
| Restore the middle gate | — | 1.692 |

Incremental insertion and removal cover transforms, placed models, views
and lights. Transactions with dependencies such as game-defined component
references or unloaded places still use the full composer.
