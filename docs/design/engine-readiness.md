# When to build the editor

LongVoxel should serve a space strategy game, a voxel sandbox, a fantasy
RPG and a dense open-world city. The first editor needs a stable interface
to the runtime for creating, inspecting, changing and testing content.
Use the [ledger](../../TODO.md#editor-readiness-ledger) for the current
implementation status. The checks below describe the intended coverage.

## Shared work before the editor

- **Projects and assets.** Open a project in a new location, resolve its
  assets by logical name, find all users of a changed asset and reimport
  it without losing placed instances or material assignments. A failed
  import leaves the current scene usable and identifies the bad input.
- **Scenes and entities.** Expose stable IDs, transform hierarchies,
  component metadata, defaults, references and validation to game code.
  Add, duplicate, reparent, disable and remove nested instances. Undo a
  group in one step. Save and reopen with the same resolved world. A
  failed edit must leave history, picking and the viewport untouched.
- **Large worlds.** Test both signs of every coordinate axis. Save a
  hand-built site, leave its detailed streaming window, see the right
  distant silhouette, return and pick the same object. Page authored
  data under a byte budget. Keep distant simulation state independent of
  the active camera and rendering detail.
- **Game code.** A game can define components and systems, use a fixed
  tick, resolve input actions, query the world and drive a camera without
  depending on the editor. Test with and without a window. Play and Stop
  recover the authored state. Give game-owned data a versioned save path.
- **Presentation.** Validate camera and pointer rays, text, gizmos, debug
  drawing, scaling, focus and input capture. Check multiple material
  palettes, local and emissive lighting, animated actors, audio and
  graphics settings in authored scenes.
- **Diagnostics and performance.** Attribute frame time to CPU work,
  GPU passes and presentation, and report streaming backlogs, memory
  peaks and stalls. The target is at least 250 FPS at the 1% low in
  native 2560×1440 fullscreen Alpine with effects, simulation and
  streaming. Track full pixel tracing, fixed fractions and the adaptive
  setting separately. Retain bad runs and pair speed checks with image
  and geometry comparisons.

## Cross-game checks

| Example | Pressure on the engine | Useful test |
| --- | --- | --- |
| Space strategy | Many entities, sparse space, very different time and camera scales | Pause, step and accelerate fleet simulation, select a group across a large coordinate range and inspect it after a camera jump |
| Voxel sandbox | Heavy terrain edits, sparse persistence, collision and procedural generation | Dig and build across page boundaries, undo, unload, return and walk over the saved surface |
| Fantasy RPG | Actors, animation, navigation, interaction and audio | Spawn a party from authored templates, change a route with a voxel edit, animate and select one member and reload its state |
| Open-world city | Crowds, nested prefabs, dense local lights, streaming and sound | Cross districts while objects move, keep their identities and test shadows, reflections and spatial audio indoors and out |
| Large battles | Tens of thousands of independently identifiable units, shared animation and formation movement | Move formations across terrain, select units, cross detail levels and zoom from ground level to the whole force at a 250 FPS 1% low |

These are test scenarios. The game owns rules such as diplomacy, crafting,
quests and traffic. Engine interfaces should let a project implement them
without changing the renderer or the viewer.

## Later work

Track the [template workflow](../entity-templates.md), asset dependencies and hot
reload, project builds and exports, scripting and plugins, profiling
views, replay and network replication, game UI layout, localization,
accessibility, animation state machines, spatial audio mixing, path updates,
multiple controllers and platform support. A feature can move forward
when a concrete game or editor operation needs it. The current pause on
physics, water, smoke and debris remains in place.

## Editor direction

Build a full graphical editor around a live central viewport. Keep a
persistent scene hierarchy on the left, selection and component inspector
on the right, Assets below and edit/play controls above. Every panel stays
available during scene edits. Keep the terminal aesthetic in the
typography, deliberate spacing, command line, restrained colours and
visible keyboard hints. Use highlights, icons, thumbnails, handles and
previews where they convey more than text. Keep focus, the active mode,
selection and unsaved changes legible at different display scales.

Give every command a single implementation shared by pointer controls,
menus, search and keyboard input. Support Vim-style motions, counts,
search and command entry. Normal mode navigates, text fields accept
literal input and Escape returns to navigation. Keep shortcuts scoped to
the focused panel. Hand control to the game during Play and offer a
reliable way back. Existing viewer shortcuts are a testing interface.

Verify a complete workflow in one editor session. Import a model, find it
in Assets, place it, edit its transform and components, change its parent,
undo and redo the edits, save, reopen, then playtest and return to editing.
