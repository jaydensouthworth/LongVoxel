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
files through `File` layers. Define data shared between projects in a
scene dependency. Source editing and automatic file watching are separate
from these scene operations.
