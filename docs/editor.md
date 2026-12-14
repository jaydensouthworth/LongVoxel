# LongVoxel editor

Run `voxel --edit --scene waystation` from the project. The hierarchy,
inspector and asset browser surround a live viewport. Select a gate, press
**F** to frame it and **E** to show its rotation rings. Use **Ctrl+Shift+S**
to make your own scene copy. The picker opens the copy after saving it.

## Controls

All docked text fields support selection with the mouse or **Shift+arrows**,
**Ctrl+A** to select all and **Ctrl+C/X/V** for copy, cut and paste.
**Ctrl+Left/Right** move between words and path segments. In the import
field, plain Left and Right still cycle the fallback material.
**Home/End** move to the ends of the field. **Ctrl+U/K** delete before or
after the cursor (file pickers reserve **Ctrl+K** for the preceding row).
Pasting multiple lines inserts spaces at line breaks and waits for Enter.

| Work | Keys and pointer |
|---|---|
| Switch panels | **Tab** and **Shift+Tab** cycle panels outside text fields and tools. **Ctrl+1** hierarchy, **Ctrl+2** viewport, **Ctrl+3** inspector, **Ctrl+4** assets. **Ctrl+W** then **h k l j** goes left, up, right or down. **Shift+Space** maximizes the scene. Drag a divider to resize. `:layout` restores the default. |
| Menus | **F10** opens the title menus. Move with **h j k l**, press **Enter** to run, **Esc** to close. **Alt+F/E/C/V/A** opens File, Edit, Create, View or Assets. Right-click a hierarchy item, field or asset for its actions. **Shift+F10** targets the focused panel. |
| Browse | **j k** move, **h l** fold or unfold, **gg** first, **G** last. **/** filters entities or assets. **Enter** opens the result. **Esc** leaves the field. |
| Run commands | **:** or **Ctrl+P**, then type a few letters. Cycle with **Tab**, **Shift+Tab** or **Ctrl+N/P**. Up and Down recall commands. **Enter** runs one. **Ctrl+U** clears back to the start, **Ctrl+W** deletes the preceding word. |
| Documents | **Ctrl+N** new, **Ctrl+O** open, **Ctrl+S** save, **Ctrl+Shift+S** copy. `:reload` reloads from disk. A prompt protects unsaved edits. `:wq` saves and quits. `:q!` discards changes. |
| Viewport | Hold right mouse to fly with **WASD** and **E/Q**, **Shift** fast, **Ctrl** slow. Middle mouse pans, **Shift** + middle orbits, scroll zooms towards the pointer. **F** frames the selection. |
| Place and edit | Select an asset and click a surface. **I** imports a file and **R** reimports the selected asset. In the scene **W E R** select move, rotate or uniform scale. **Ctrl** snaps a drag. **Esc** cancels. In the viewport arrow keys and **Page Up/Down** move by one voxel, **Shift** by one metre. |
| Components | **n** new root, **N** new child. **Ctrl+3** then **j k** to a field and **i** to edit. Click a field for direct input. `:add Light`, `:rename Entrance`, `:remove Light`. **Shift+A** switches between the active entity and the fields shared by a selection. |
| Test | **F5** Play or Stop, **F6** Pause or Resume, **F7** one step while paused. Click the game to capture mouse and keyboard input, **Esc** to release. The status line shows who has control. Stop restores the edit camera and authored simulation. The preview trace selector is independent of the game's graphics settings. |
| Capture | **F12** saves the viewport, including visible guides or game UI. **Shift+F12** includes the docks. The PNG goes in `screenshots/<scene>/` in the project. |
| [Console and profiler](#console-and-profiler) | **Ctrl+5** console, **Ctrl+6** profiler. Use **Space** to hold or resume and **Esc** to close. In Play release the pointer first. |
| History | **u** or **Ctrl+Z** undoes, **Ctrl+R**, **Ctrl+Y** or **Ctrl+Shift+Z** redoes. |

## Inspecting a running game

During Play the lower dock shows live scene, camera, physics and streaming
data. On wide displays a crowd breakdown shows how many units made it to
each rendering path. Values refresh five times a second and after each
step. The hierarchy and component inspector are read-only.

* Release game input with **Esc**. **Ctrl+1** focuses the hierarchy. Search
  with **/**, move with **j/k**, and fold or descend with **h/l**.
* **Enter** or **Ctrl+3** focuses the selected object's properties. Use
  **/** to filter, **j/k** to move and **y** to copy a value. The position
  above the component fields is in world metres. A simulated body shows its
  centre of mass. Transform fields below it show the authored local pose.
* **F6** pauses the game. Click visible geometry in Game to inspect the
  corresponding scene entity. **F7** advances one fixed step.
* **F5** stops Play and restores the edit selection, filters and previous
  dock. If that dock was Project, **Ctrl+6** recalls the last open Play
  profile. These inspection actions leave the undo history unchanged.

## Console and profiler

Both panels live in the lower dock. Use the View menu or the title
buttons when there is room. During Play press **Esc** to release captured
game input before using editor shortcuts. Click the viewport to resume
playing. Game-specific controls stay inside the game viewport.
The [formation example](formations.md#ordering-units-during-play)
includes an optional HUD for controlling large groups.

### Console

Use **Ctrl+5**, `:console`, or `:messages word`. The viewer continues
to write to stderr. The editor also keeps the last 1,024 message rows
that pass the normal `RUST_LOG` filter, starting at launch with `--edit`.
Attaching later starts collection at attachment. Each entry records
elapsed seconds, severity, module and text. Consecutive duplicates share
a row. Very long messages are truncated within 4,096 bytes.

* **/** filters on any combination of words in the source, severity and
  message. **Enter** accepts the filter. **Esc** restores the previous one.
  **w** cycles all, warnings and errors, or errors only.
* **j k**, Page Up/Down or the wheel select rows and hold the list.
  **h l** scroll a long message horizontally. **y** copies the selected
  line with its timestamp and source.
* **Space** resumes following the tail or holds a snapshot. Messages
  continue arriving in the background. `:console clear` empties the
  in-memory list.

### Profiler

Use `--edit --profiler` to open the profiler at launch. The header
identifies the swapchain's presentation mode and flags Vulkan validation
when the engine enabled it. Validation, a synchronized display and a
nested compositor can change wall time considerably. The window size
and the selected draw's trace area can differ. **px** is the trace area.
Resizing docks changes the working area without rebuilding the renderer.
The exported CSV includes both sizes, the presentation mode and whether
validation is enabled.

For a comparable native capture, add `--bench-screenshot` to a
`--bench` run. It copies the final window after the last interval starts,
before presentation, and encodes it after GPU completion. For example,
`voxel --edit --profiler --scene ridgeline64 --fullscreen --width 2560
--height 1440 --full-start --bench-speed 0.4 --bench 24 --bench-screenshot`.
See [measured viewport times](../tools/measure/formation-flight.md#docked-editor-viewport).

Use **Ctrl+6** or `:profiler` and enlarge the bottom dock for the pass
breakdown. Each graph column retains its slowest frame. The blue line
shows GPU time on those frames. Gold bars exceed the 4 ms budget. Red
tips mark peaks outside the chart range. Select one to read its actual
duration. **f** jumps to the slowest frame, **j k** and **h l** step
through individual frames, **Space** resumes live updates and **d**
switches CPU and GPU detail. **y** copies the displayed sample as CSV.
Use `:profiler clear` for a fresh window.

The last 2,048 draw records include resolution, trace fraction, terrain
memory and backlog, walker detail counts, simulation tick lag and
outstanding paths. **F6** holds the Play data during pause. If the
profiler is open, **F5** Stop retains the Play snapshot. **Space**
returns to Scene timing.

Wall time spans successive acquisitions. A 1% low is 1,000 divided by
the wall time in milliseconds at sorted index `floor(0.99 * n)`.
Switching between Edit and Play starts a new series. Paused intervals
and intervals crossing a clock reset are excluded. The CPU view includes
fence and acquire waits, preparation, recording, pacing, queue submission
and presentation. A presentation call can display the preceding frame.
GPU queries return asynchronously and match their submitted draw number.
An absent query leaves blank CSV cells. GPU total includes setup and copy.
CPU and GPU work overlaps, so adding these measurements double-counts time.

Editor timing includes its window and docks. Use the [fullscreen
flights](../tools/measure/formation-flight.md#live-orders-on-the-ridge)
for comparable game numbers.

## Inspector controls

For multiple selections, start with the active row or choose **shared**
with **Shift+A**. For example, try `:select first, second, third` in
`waystation`, then **Ctrl+3** and **Shift+A**. Only fields present on
every member appear. Different values show a dash or a mixed indicator.
Focus a number to see its range. **Left/Right** or dragging offsets
each value from its own starting point. Typing with **i** sets one
absolute value for all members. One undo restores the whole operation.
Reset reverts each member's override or applies its own component
default. Changing the selection returns the inspector to the active row.

Press **Ctrl+3**, then **/** or **Ctrl+F** to filter properties by
component and field. For a camera, type `flight ground` to find
`over_ground_m`. For a company, `form size` keeps both size axes
together. Matching fields inside folded components appear temporarily.
**Enter** keeps the results. **j k** move between values, **i** types
and **Esc** clears the filter. Clearing restores the original folds
and keeps the focused field in view when it is still visible.

**Add component** offers the assets available in the scene when a
component needs one. **Tab** completes the name. For example, use
`:new empty Survey` and `:add Formation worker` in `walker` to create
a group of sixteen units. Set its size and spacing per axis. Try
`:add Animated worker` for a single voxel character, or
`:add MeshActor fox` in `courier` for a skinned mesh. The clip picker
lists animations from that rig or mesh. Audio playback choices include
events on the nearest animated ancestor.

Click a number to type or drag it left and right to adjust it. Release
commits one edit. **Esc** cancels. The arrow keys step a selected number.
Hold **Shift** for ten steps. **Backspace** resets the field to its
registered default, or removes the override on the active layer. A reset
on a position or rotation axis applies to the entire vector.

**Enter** on a checkbox toggles it. On an asset name or other choice,
use **j k** to choose, then **Enter** to apply. **/** or **Ctrl+F** filters
by words. Navigate while typing with the arrow keys or **Ctrl+N/P**.
**Tab** switches between the filter and the results. **Esc** clears
the filter, then cancels. From the list **i** opens the text value,
including custom bindings such as `OnMarker("foot.left")`.
Click a color or use **Enter** to open the picker. **h l** adjust
saturation, **j k** brightness and **Shift** with a direction changes hue.
For a bright light the picker keeps the original HDR multiplier.

A game can set `Kind::controls` on its registered components. Each pair
names a field and a `voxel_scene::FieldHint`. Use `Definition("sound")`
for a named sound, `Choices` for RON literals, `Number` for a unit,
step and drag limits, and `Color` or `OptionalColor` for linear RGB.
Use `Vector` for two to four named axes and `Options` for choices based
on the selected entity. Set `Kind::from_asset` to a `ComponentAsset`
with the definition kind and a function that builds initial component
fields from the chosen asset. The component reader still validates saved
values.

## Placing characters

In `walker`, drag **worker** from **Assets → rigs** onto a surface or
type `:rig worker`. **L** cycles animation clips and **G** switches
between one character and a 4 × 4 group. `:formation worker` opens
group placement directly. **R** turns by a quarter turn, **Y** accepts
an angle in degrees, **S** cycles snapping and **T** repeats placement.
Click to commit one undoable entity. Drop on a hierarchy row to parent it
at that row's local origin. Rig instances require unit scale.

The preview samples the starting pose. A formation preview shows its
intended spacing on a plane. With **follow terrain** enabled, the engine
checks real ground and moves obstructed slots to clear ground when placed.
**H** switches between terrain following and the authored plane. A world
without a height source starts on the plane. Adjust rank and file counts,
spacing and speed in the inspector.

### Patrols

With a formation selected, click **draw route** in the inspector or
use `:patrol`. Point **0** is the formation's anchor. Click the ground
to append a point, **Shift+click** to insert one after the selection,
or drag an existing numbered marker. **S** toggles voxel snapping.
The last leg returns to the anchor. The line shows the planned route.
Individual units follow their own paths around obstacles.

Use **j k** to select points and **J K** to reorder them. **A** adds
an exact offset and **I** edits the current one. Type local X Z in metres
on terrain, or X Y Z for a free route. **D** removes a point. **U** and
**Ctrl+R** undo and redo individual route edits. **Enter** commits
the whole patrol as a single scene change. **Esc** cancels the active
drag or numeric field, then the route. **F5** runs the scene from
the game's spawn camera after applying.

Large formations stay visible while the status line shows **planning routes**.
Keep editing or undo during that time. The last complete preview gives
way to the new one when it is ready. Save and Play wait for a valid
route. If the ground cannot fit the formation, move it, change its
size or waypoints, or undo.

## Animation timeline

Open `voxel --edit --scene walker`, type `:select worker`, then press **F8**
or click **timeline** in Assets. The lower dock shows a time ruler, events
and scrollable tracks. The viewport samples the selected actor, including
its pickable geometry and shadows. The simulation stays paused. Previewing
doesn't fire game events or audio. **F5** plays the authored scene and
returns to the paused preview when you stop. **F8**, **Esc** in the
timeline or `:assets` restores the regular edit pose and asset tiles.

| Action | Keys or mouse |
|---|---|
| Play or pause the preview | **Space**. Click or drag the ruler to seek. **Home** and **End** reach the first and last instant. **t** or `:time 0.75` goes to a precise second. |
| Travel | **h l** step at 60 frames per second. **12l** skips 12 frames. **H L** jump between points on this row. **j k**, wheel or **Page Up/Down** move between tracks. **gg** reaches events, **G** the last track and **3G** track 3. |
| Choose a clip | **[ ]** preview the previous or next clip. **Enter** assigns a preview to this actor. `:timeline travel` auditions a named clip and `:clip travel` assigns it. If the entity has two actors, use `:timeline mesh travel` or `:timeline voxel march`. |
| Edit a voxel clip | **Ctrl+D** or `:copyclip reach` copies it and assigns the copy in one undo step. **d** changes duration, stretching keys and events together. **o** toggles looping. |
| Insert or edit a voxel key | Select a bone and press **i**. Enter three XYZ offsets in metres followed by three XYZ rotations in degrees. **Enter** without typing inserts the current interpolated pose. `:key 0 0.1 0 0 0 -27` raises and tilts the selected bone. |
| Add an animation event | **m** or `:marker foot.left` inserts an event at the cursor. On the event row **i** renames the selected event. |
| Move or remove a point | Drag a key diamond or event flag. Release to commit one edit or **Esc** to cancel. **Shift+T** sets the exact time. **Delete** removes the selected point. **u** undoes and **Ctrl+R** redoes. |

Clips and events belong to the shared rig or mesh definition. Make a
copy of a voxel clip before changing it for one actor. With the
`courier` scene select `courier` and try the same transport on the
skinned GLB. GLB keys and durations belong to the source file. The
scene can still edit the event rows and choose the active clip.
The [marker example](../assets/scenes/footsteps/) uses events to
trigger sound during play.

## Finding source files

Press **I** then **Tab**, click **Browse** on the import form, or use
`:browse` to choose a file in the Assets dock. The browser starts in
the project's scenes directory. `:browse project://assets` starts in
another directory. **R** on an imported asset then **Tab** reveals its
existing source. Replacements only list matching source types.

- **j k** move. **g G** jump to the first or last row. **h** goes up
  and **l** opens a directory or chooses the current file.
- **s** goes to scenes, **a** to the active layer, **p** to the project,
  and **Shift+H** to your home directory. **.** shows hidden files.
- **/** filters by words. Use the arrow keys or **Ctrl+N/P** to move
  while typing. **Tab** returns to the list and **Esc** clears the filter.
- Click a file or press **Enter** to fill the path. Check the fallback
  material or replacement target, then **Enter** to import. **Esc**
  in the list restores the previous path.

## Building a player

Open **File → Build project** or enter `:package builds/demo`. The
output is a new directory relative to the project root, or an absolute
path. Saving a build never replaces a previous folder. Use **Ctrl+S**
to commit pending edits to disk first.

- Use `j` and `k` to move through scenes. **Space** toggles inclusion,
  **Enter** sets the entry scene and `a` switches between all scenes
  and just the entry. The checkmarks and start marker are clickable.
- `o` edits the destination. `p` includes the running native executable
  as the player. Use a release build of the editor for a release player.
  `s` includes authoring files such as OBJ or VOX inputs. The panel
  starts with the open scene, a player and runtime assets.
- **Ctrl+Enter** starts the job. You can continue editing while it
  copies and verifies the saved files. **Esc** hides the dock. Open
  it again with `:package` to see the result. Press `x` in the build
  dock to cancel a running job. Closing its document cancels the job.
- `v` checks the output again. Use `:verify builds/demo` to inspect a
  folder from another session. Launch the bundled `voxel` to play.

The [packaging guide](project-packages.md) covers system dependencies,
extra game inputs, the manifest and command-line builds.

## Browsing scene assets

Focus Assets with **A** and switch between tiles and a compact list with
**Shift+L**. A list row selects without starting placement. The action at
its right or **Enter** starts placement or painting. **Page Up/Down**
moves a page, **gg** and **G** jump to either end and **24gg** goes to
result 24. Drag a scrollbar to move through long lists. An `@` before the
position means the selection is outside the visible rows. Click the counter
to show it again.

Press **/** to search. Terms can appear in any order. Try
`t:model -rail path:waystation` or `"yard:post"`. Use **Enter** to keep
a filter and **Esc** while typing to recover the previous filter, selection
and scroll position. Outside the text field **Esc** clears an active filter.
The list shows the defining layer. A shortened name keeps its suffix visible.

## Project library

**Shift+P** switches between scene assets and Project. **Ctrl+Shift+P**
starts a project-wide search. The command `:project t:scene` shows all
scenes. **Ctrl+Shift+F** still aligns a selected camera. The scene view
remains live and the inspector stays available.

Use **Ctrl+W** then **o**, the expand icon beside the pane name or
`:wide` for a full-width lower dock. Drag its top edge anywhere across
the window. Toggling back restores the original height. Play uses the
regular dock and Stop restores the previous layout, selection and filter.

The library scans the project's `assets/` and configured scene folders on a
worker. It merges referenced files outside those folders, skips links
during directory traversal, and includes unsaved definitions and unloaded
regions. A shared definition is listed once. Broken scenes report issues
while the other scenes remain accessible. **Shift+R** refreshes the index
after external changes. Use `:audit` for the dependency report.

| Task | Controls |
| --- | --- |
| Search | **/**, then terms like `path:"market square" ext:vox -arch_02`. **Enter** keeps the search. **Esc** cancels while typing, then clears an active filter. |
| Narrow the list | Use `t:model`, `t:prefab`, `t:sound`, `t:scene`, `is:definition`, `is:current`, `is:source`, `is:unlinked` or `is:missing`. Both folders and names are searchable. |
| Navigate | **h/l** move between folders and items. Use **j/k**, **gg**, **G**, counts and **Page Up/Down**. **Enter** on a folder includes its subfolders. **Backspace** goes up. **o** locates a result in its folder. **[** and **]** restore the previous or next location. |
| Keep items handy | **Space** toggles a pin. Recent holds 40 items. Both are local to the project's editor cache and leave scene files unchanged. **y** copies the file path. |
| Use a result | **Enter** or the row action starts placement, opens a document, fills in the import dialog, or follows references. **s** reveals a current asset in the scene gallery. **Shift+U** finds users. Opening another scene offers to save unsaved changes. |

**Batch import.** Search for `is:unlinked path:"market square"`, then use
**Ctrl+A** to mark every result, including those off screen. **v** or
**Ctrl+click** toggles one item, **V** or **Shift+click** adds a range.
Marks survive folder navigation, new searches and refresh. The **marked**
collection shows the whole selection. **Esc** clears the marks.

### Sorting and filtering

Press **Shift+S** or click **sort**, use **h/l** to move and **Enter** to
apply. **Esc** cancels the choice. You can also click an order or type
`:sort size`. Match ranks by search relevance. Name, type and folder sort
alphabetically. Size, latest and uses put the biggest files, most recently
modified files or most referenced items first. Ties keep name order.
Selecting a sort keeps the cursor on the same item. **Home** jumps to the
first result.

| Example | Result |
| --- | --- |
| `ext:glb size:>1MiB age:<7d` | Mesh files over one MiB modified in the last week |
| `is:source -ext:wav size:>=50KB` | Non-WAV source files at least 50,000 bytes long |
| `is:used t:model uses:>=2` | Model definitions referenced by at least two entities or definitions |
| `is:unused t:sound` | Sound definitions with no direct references in the indexed scenes |
| `is:duplicate` | Repeated names across folders and scenes. This compares names without case, regardless of file contents. |

Sizes without a unit use bytes. Age uses seconds, **m**, **h**, **d** or
**w** and applies to files. Use **Shift+R** to refresh. Usage counts
include authored references from inactive entities and other definitions,
including rigs and prefabs. A shared definition sums direct uses across
scenes. File counts track links in the index. A script can still look up
an asset by name, and a broken scene may be missing from the scan.
Review dependencies before removing content.

### Collections and saved searches

Press **b** in Project or enter `:collections` to see the saved list. Type
`:collections winter` to filter by name. **/** filters while the list is
open. Use **j/k**, **gg**, **G** and **Enter** to open a result. **Esc**
cancels a pending removal, clears the filter or returns to Project.

- To collect an exact selection, mark items across folders and press **b**
  then **n**. Give the set a name and press **Enter**. Without marks,
  **n** collects the current item. To change a set, mark items in Project,
  open the saved list and use **a** to add or **x** to subtract the marks.
  The list reports missing members and remembers their paths in case
  they return.
- For a list that updates as the project changes, select a folder or
  search all items, then press **b** followed by **s**. Opening this
  search runs its query on the current index with the saved sort order. For example, save
  `is:unlinked ext:glb` to see which meshes still need importing.
- Use **r** to rename a saved entry or **Delete** then **Enter** to
  remove it. The editor keeps these lists in the project's local cache.
  Changing a list leaves source files and scene data alone.

### Importing several files

Press **i** or click **review** to inspect new sources. The button counts
eligible sources. When the marks contain none, click the marked count to
clear the selection. Linked files,
definitions and missing files are skipped. Move with **j/k**, change the
voxel fallback material with **h/l**, and drop unwanted entries from the
batch with **x**. **Enter** converts all inputs on a worker. Duplicate names
get suffixes. A failure or **Esc** during conversion discards the staged
files and leaves the scene unchanged. On success **last import** lists the
new assets. **[** returns to the previous search. **Ctrl+Z** undoes the
whole group and **Ctrl+Y** restores it. The managed revisions stay on disk
for redo. Save the scene to keep the definitions.

To exercise large lists on CPU run
`cargo test -p voxel-app --lib large_project_search -- --ignored --nocapture`.
It generates 20,000 extra model definitions and 84,000 source files in a
temporary project, checks matches while typing and deleting query prefixes,
and reports scan and filter times. It also selects everything, opens
import review, saves a collection, reloads the project and verifies the
membership after the write. It reports time spent by the UI separately
from worker time. For definition updates and undo use
`cargo test -p voxel-scene --lib large_asset_table -- --ignored --nocapture`.

## Following asset references

Select a card in Assets and press **Shift+U**, or right-click it and
choose **Find references**. For an exact lookup run `:uses template lantern`
in Waystation. The first three matches are the individual lamps. The
three gates also depend on this template. Enter `/direct` to isolate the
direct users, then **Ctrl+A** to select and frame the matches in the active
scene. **Esc** clears the filter, then closes the dock.

| Key | Result |
|---|---|
| `j` `k`, `gg`, `G` | Move by row, go to the first or last result |
| Enter or `l` | Follow a definition or input, inspect an entity, or open its scene |
| `f` | Select a user and frame it in the viewport |
| `h` or Backspace | Go back with the previous filter and cursor |
| `d` | Browse definitions in this scene, including game-defined kinds |
| `i` | Browse file inputs across the project |
| `p` | Inspect failed scans, warnings and missing files |
| `R` | Read the project again after edits or external file changes |

The equivalent commands are `:definitions [scene]`, `:inputs [path]`
and `:audit`. The file lookup takes paths relative to the project root.
For example, `:inputs assets/scenes/yard-mesh/models/buttress.mtl`
follows an OBJ material library to the imported model and the placed
buttress. Opening a different scene uses the regular save/discard guard.

The [index](asset-index.md) includes unsaved changes in the current scene.
The worker loads other scenes and deferred places into private stacks.
**Ctrl+A** selects only resident users of the current scene. A failed
scan leaves successful results available. Resolve problems before using
an empty list as evidence that an asset is unused.

## Meshes and audio

Use **I** with a file path or `project://` path. For example, import
`project://assets/scenes/courier/courier.glb` and
`project://assets/scenes/audio/chime.wav` into a new flat scene.
The **meshes** and **sounds** tabs show the actual geometry and waveform.
Filters, **/** and the command line work on these assets.

- Press **Space** on a sound tile or click its play icon. Repeat to stop.
  `:listen chime` auditions it at the center of the stereo field.
  `:listen` stops a preview. This uses an independent audio worker.
  Leaving Edit stops the preview.
- Drag the courier onto a surface or use `:mesh courier`. Before placing
  it, use **L** to cycle between the rest pose and its clips. Click the
  destination to create a `MeshActor`. The outline and contact offset
  use the skinned mesh at rest. Motion may extend beyond that box.
- `:sound chime` arms a spatial `AudioEmitter`. Use **L** for once, loop
  or manual playback. Drop on an entity to attach it at local zero.
- Select a courier with the **stride** clip, open **F8**, enter
  `:time 0.20` and `:marker step`. Press **c** on the selected event
  or click **+ sound**, then choose `chime` and press **Enter**.
  The equivalent is `:cue chime`. It adds a child emitter listening for
  **step** on that actor. **F5** runs the animation and fires its events.
  Scrubbing remains silent. The binding follows the event name across
  clips. If you rename an event, change its emitter's playback field too.

With **Ctrl+4** focused on a tile, press **R** after editing the original.
The importer checks the new file and keeps the previous revision for
undo. [Project source tracking](asset-index.md#mesh-and-audio-revisions)
describes what travels with a build.

## Placing assets

Click a model or linked prefab to arm it, or drag a tile straight onto a
surface. Releasing a drag over a hierarchy row creates a child at the
parent's local origin. A release over a panel background cancels.
Dragging a material into the viewport stamps the current brush. A slab
still takes a second drag on the surface to define its extent.

The placement inspector edits the next instance, including pitch and roll.
A translucent preview shows the source voxels against scene depth. The
game resamples them onto the world grid on placement, so individual steps
can change on a rotated face. Geometry over 8 Mi voxels, a dimension over
2048, templates that exceed the combined bake budget and logic-only
instances use an oriented outline.
The orientation, scale and pivot determine which face touches the ground.
**R** turns by 90°, **Shift+R** reverses, **Y** enters a yaw in degrees.
**[ ]** halve or double the scale. **Page Up/Down** change the offset
along the hit normal in single voxels. **S** cycles between voxel snapping,
metre snapping and free placement. **L** cycles manual layers for a model.
**T** keeps the asset armed after a click. Every placement gets its own
undo entry. **Esc** finishes without creating another instance.

## Selecting branches

Counts apply to the visible list. **3j** moves down three rows, **4G** or
**4gg** jumps to the fourth item. In the hierarchy **:23** selects row 23,
**za** toggles a branch, **zo** opens it and **zc** closes it. **zR** and
**zM** open or close all branches. **zt**, **zz** and **zb** scroll the
active item to the top, middle or bottom wherever possible.

In the hierarchy press **v** to start a range, move with **j k** and
press **v** again to finish. **Shift** + click extends a range, **Ctrl** +
click toggles membership, **Ctrl+A** selects every row in the current
filtered, expanded list. `:select first, second` selects two gates by name
or ID. **Esc** returns to the active row.

A click in the scene picks the closest visible object. Drag left to right
to enclose geometry or right to left to include crossings. Box selection
uses geometry bounds out to 512 m and can reach behind other objects.
For a linked prefab, a matching member selects the instance. A formation
is one editable branch. Its moving units supply the bounds. Hold **Shift**
to add, **Ctrl** to toggle. A large selection uses a combined outline.

**W E R** transform a group around the center of its bounds. During the
drag, outlines preview the result. On release each selected root moves
once, including its descendants. For precise changes try `:move 0 0.125 -1`,
`:rotate y 30` and `:scale 1.25`. **Ctrl+D** duplicates branches together,
including references between them. **Delete** removes local branches or
disables inherited branches.

**Ctrl+G** or `:group Outpost` adds a parent. **Ctrl+Shift+G** dissolves a
local transform-only group. Drag rows to a new parent or to the scene name
to detach them. `:parent third` and `:parent /` do the same. These operations
preserve world poses. To reuse a branch, select its root and run
`:export archway`. Find the new prefab in Assets. `:reset` clears overrides
and `:unpack` makes ordinary entities from a linked instance.

## Comparing prefab overrides

Click **overrides** under a linked entity's name in the inspector. The
same panel opens with `:overrides` or **Assets → Prefab overrides**. It
uses the lower dock so you can inspect a child or change its properties
while watching the comparison. Each row shows the member, property,
inherited value and value in the active scene layer. Select a different
instance to compare it, or an ordinary entity to return to Assets.

| In the comparison | Action |
| --- | --- |
| `j` / `k`, `gg`, `G`, counts, wheel | Navigate changes |
| Click a row, `Enter` or `l` | Select the member in the hierarchy and inspector |
| Click the root name or `h` | Select the owning instance |
| **revert** or `Delete` | Remove just this field change, component addition or component removal |
| **fork** or `v` | Name a linked variant, switch this instance to it and reveal the new prefab in Assets |
| **share** or `a` | Promote the instance's member changes to the scene's prefab definition |
| **reset all** | Remove this layer's member overrides across the instance |
| **unpack** | Convert the instance to ordinary entities, retaining their IDs |
| `u` / `Ctrl+R` | Undo / redo |
| `Esc` | Return to Assets |

Try `:select first` and `:overrides` in Waystation. The entrance lamp
has a local name and intensity. `:fork welcome` keeps those choices in
a variant that follows the gate. `:share` applies changes to instances
and named variants that use this definition. Local changes on other
instances still win. These operations create new files, leave original
source files intact and each take a single undo. Save with `Ctrl+S` to
keep the new registration. See [named variants and shared changes](entity-templates.md#named-variants-and-shared-changes).

## Editing layered scenes

**File → Scene layers** and `:layers` list the scene files from strongest
to weakest, with dirty flags and counts of entities and sparse overrides.
Type part of a filename, then **Tab** and **Enter**. You can also click a
file under **World → composition**. Locked files are read-only.

- `:layer root` writes changes in this scene, which is the default.
  Editing an inherited entity here records only the changed fields.
- `:layer source` selects the file that introduces the active entity.
  For a linked member this is where the prefab was placed.
  `:layer 1` selects the first file in composition order. The amber
  filename in the title bar means edits affect a shared file. Other
  scenes that include that file will pick up those changes on reload.
- A gold underline in the Inspector marks an override in the active
  file. The Inspector shows the final values, including any edits in
  stronger files. `:revert` removes this file's overrides on the selected
  entities together. It leaves definitions and other selections' overrides
  intact. **u** and **Ctrl+R** follow the original file across layer switches.
- `:wlayer` writes only the active scene file. **Ctrl+S** writes all
  changed files and voxel stores. Choose the voxel brush destination
  separately with `:sculpt`.

### Linked scene variants

**File → New scene variant** or `:variant Dusk` opens a new scene that
inherits the last saved version of this one. If there are unsaved edits,
choose **s** to save them first, **d** to use the version on disk, or
**Esc** to stay here. **Save As** copies local assets and brush data when
you want a separate working copy.

Variants use ordinary scene files. Inherited entities, generator settings,
media, and painted terrain follow the base on reload until overridden.
New strokes go into a local **sculpt** store and placements can use the
**additions** list. A variant of a variant gets fresh names such as
**sculpt-2**. The World and brush panels mark external brush stores in
amber. Choosing one of those stores edits shared terrain directly.
Packaging includes the referenced scene files and brush pages.

## Worlds and brushes

**Ctrl+N** presents the recipes in the game's registry. Workshop starts
with a floor, Empty with a construction grid. Alpine range composes a
project's Alpine layers with its own placements and voxel edits. Asteroid
belt generates ore bodies in three dimensions with a star backdrop.
The command line uses the same registry and project checks.

```sh
voxel --new-scene --list
voxel --new-scene orbital:belt Nadir
voxel --edit --scene Nadir
```

Press **o** or click the scene name to inspect the generator and its
placement rules. Edit a parameter with **i**, or try `:generate tilt_deg -32`
and `:generate seed 19`. The current view stays usable during generation.
The editor installs a finished rebuild together with its new world data.
Undo and redo also regenerate. Saved layers keep handwritten additions
separate from generated terrain. Changing the terrain can expose or bury
a prop. Its authored coordinates stay fixed.

**Backslash** toggles a grid. `:grid y 3.75` sets a horizontal work plane
at 3.75 m. X and Z give vertical planes. A nearer surface takes priority.
The grid disappears in Play. Use `:place module` in the belt or choose
a model in Assets. Select a material or press **B** to open the brush.
**[ ]** change size, **x** switches add and carve, **s** samples, **v**
cycles box, ball and slab. Drag a slab and release to make one undoable
edit. **Esc** cancels. `:sculpt excavation` targets the belt's edits layer.

Games register generator code, typed parameters and starter layers in
one place. See [the application registry](../crates/voxel-app/src/content.rs)
and [the orbital example](../crates/voxel-app/src/content/sector.rs).
`Registry::scene_recipe` supplies the label and a function returning a
`Layer`. `Registry::generator` binds a kind to its source builder.
`Scene::generator_parameters` and `Scene::layer_parameters` feed the
inspector. Use `generator_pack` only for generator libraries. Shared game
components and logic need `pack` so save compatibility tracks them.

## Voxel regions and reusable models

Press **Shift+B**, choose **Create → Select voxel region**, or press **t**
in the brush. Click two opposite corners on voxel faces. The amber outline
encloses both corners. For exact bounds press **i** or use
`:region 409 128 473 422 175 486` to select part of the first pillar in
Waystation. All coordinates are absolute fine voxel indices.

| In the region tool | Action |
|---|---|
| **h l**, **[ ]**, **k j** | Move the box along X, Y or Z. Hold **Shift** to adjust the high corner. |
| **y** or **d** | Copy or cut the selection. Cut writes air into the chosen edit layer and can be undone. Both start a live paste preview. |
| **x**, **r**, **z** | Turn the copied grid 90 degrees around X, Y or Z. Each voxel stays intact. |
| **h l**, **[ ]**, **k j** during paste | Offset the paste by one voxel. **Shift** moves by 16. |
| **a** | Include air so that voids in the source carve the destination. Otherwise empty cells leave it alone. |
| Click | Paste once and keep the preview active. Each paste takes one undo step. |
| **m** or `:extract Plinth` | Write the selection or oriented clipboard to a new native model in Assets. **Enter** starts placement. |
| **t**, **p**, **Esc** | Start a fresh selection, recall the clipboard or leave the tool. |

`:yank` and `:cut` accept the same optional bounds as `:region`.
`:paste 384 128 480` places the low corner exactly. `:paste!` includes
air. The clipboard survives opening a different scene. Materials resolve
by name, so a missing material stops the paste. The receiving scene sets
voxel size. Selection includes generated interiors, static placements and
authored edits. Characters, entity links and lights stay in their scene.
Use prefab export to preserve a hierarchy.

Selections allow up to 8,388,608 voxels and 4,096 per edge. A preview
over 2,048 on any edge uses the bounding outline. Reading and writing
assets run on workers. Leaving the tool cancels an unfinished operation.
Export stores an immutable LVM. Undo removes its registration and leaves
the file available for redo.

## Creating a material

Press **Shift+M** or click **+ paint** in Assets. Give the material a
unique name and press **Enter**. You can also run `:newmat amber`.
Drag the gradient and hue strip or type an sRGB value such as `#EF8D32`.
The linear row takes three numbers. Change the surface with **h l** or
the arrows. Hard, solid and foliage expose variation and drift. Clear
exposes absorption per metre and surface reflectance. Emission scales
the linear radiance. Wind makes the material sway.

- **Ctrl+Enter** applies a draft. **Ctrl+B** applies it and arms the
  brush. **Esc** closes the draft. Canceling a background rebuild leaves
  the draft available to correct or retry.
- Select a material and press **m**, click its sliders icon or run
  `:editmat amber`. **Ctrl+D** copies the draft to a new slot.
- A palette has 255 named slots plus air. Existing slots and physical
  properties stay fixed. Color and surface edits rebuild the trees.
  An emission-only change uploads the palette. Use **Ctrl+S** to write
  both the scene and the voxels painted with it.

## In-game inspection with --view

Press **Tab** to pause the scene in the editor. Click a visible voxel limb to
select its actor. The outline follows the current pose. A wall or body in
front takes the click. Press **Tab** again to resume the animation.
[Walker scene and rig authoring](voxel-animation.md).

With the default project controls, **F6** switches between flying and walking. While walking, **WASD** moves along the ground, **Left Shift** runs and **Space** jumps. The player is 0.625 m wide and 1.75 m tall, with an eye height of 1.625 m. Walls, floors and ceilings use the scene's solid voxel materials. Liquids and foliage with no collision allow passage. Start walking from a camera position with room for the player. Entering the editor returns navigation to flight.

While grounded, the player climbs a voxel riser when there is room for the full body above it and solid footing on the tread. Short downward steps keep the player grounded. Steeper drops use gravity. The default maximum rise or drop is 0.25 m (four voxels). Set `--walk-step-m 0.0625` to allow one voxel, or `--walk-step-m 0` to turn automatic stepping off. Games can set `Character::max_step_m` directly.

Open the authored stair fixture with `voxel --view --scene crates/voxel-scene/tests/data/stairs/stairs.scene.ron`. Press **F6** and hold **W** to climb four 6.25 cm risers, descend and reach the wall.

## Gameplay controls

Press **F2**, then click **Controls** in Play or Edit. Up and Down select an action. Left and Right select one of its bindings. **Replace** or **Enter** captures the next key, mouse button, gamepad button or stick direction. **Add** or **Insert** keeps the existing bindings and adds an alternate. **Remove** or **Delete** clears the selected binding. **Esc** cancels capture. **Use project binding** or **Backspace** restores the project's controls for the selected action.

Changes apply immediately. **Save for next launch** or **Ctrl+S** writes player overrides to `controls.ron` beside that project's graphics preferences. The project file continues to supply defaults for all other actions. Timed benchmark flights use the project's controls.

Games can override keys, mouse buttons and gamepad controls in the optional `input` map in `project.ron`. The viewer reads it on launch and logs the active controls. For example, these fields inside the project record use arrows for movement and **J** to jump.

```ron
input: {
    move_forward: ["ArrowUp", "KeyI"],
    move_backward: ["ArrowDown"],
    move_left: ["ArrowLeft"],
    move_right: ["ArrowRight"],
    jump: ["KeyJ"],
    toggle_walk: ["F7"],
},
```

| Action | Default keyboard | Default gamepad | Behavior |
| --- | --- | --- | --- |
| `move_forward`, `move_backward`, `move_left`, `move_right` | `KeyW`, `KeyS`, `KeyA`, `KeyD` | Left stick | Move while held in flight or on foot |
| `fly_up`, `fly_down` | `Space`, `KeyC` | South, East | Rise or descend while flying |
| `fast`, `slow` | `ShiftLeft`, `ControlLeft` | Left shoulder, right shoulder | Fast runs on foot and multiplies fly speed by 8. Slow multiplies fly speed by 0.15 |
| `jump`, `toggle_walk` | `Space`, `F6` | South, Start | Act once per press |
| `look_left`, `look_right`, `look_up`, `look_down` | Unbound | Right stick | Turn proportionally, up to 2.5 radians per second |

Use case-sensitive physical key names such as `KeyQ`, `Digit1`, `ArrowUp` and `ShiftRight`. Mouse buttons use `MouseLeft`, `MouseRight`, `MouseMiddle`, `MouseBack`, `MouseForward` or a numeric identifier such as `MouseOther17`. Each listed action replaces its defaults. Use `[]` to unbind it. Several controls can drive one action, and one control can drive several actions. Releasing the last alternate ends a held action. The first click after releasing the pointer recaptures it. Subsequent clicks drive the mapped actions. Losing focus or changing editor mode clears held input. A game can also call `ActionInput::rebind` to replace an action’s bindings at runtime.

The native gamepad backend supports one Linux controller. The viewer reads the first available standard gamepad from `/dev/input/js*`. You can connect or unplug it during play. Sticks use an 18% radial dead zone and scale movement smoothly to full speed. To bind a stick or trigger in F2, push it past half its usable range. Release held buttons and recenter the sticks after connecting, returning to Play, or restoring focus. A held keyboard alternate continues moving the player when the controller disconnects.

Project control names include `PadSouth`, `PadEast`, `PadNorth`, `PadWest`, `PadStart`, `PadSelect`, `PadGuide`, and `PadDpadUp` (also Down, Left, Right). Either side can supply a shoulder, trigger, thumb click, or stick direction, for example `PadLeftShoulder`, `PadRightTrigger`, `PadLeftThumb`, and `PadRightStickDown`. The Controls panel displays the exact name when you capture a binding.

**Tab**, **Escape** and **F11** are reserved for the viewer. Gameplay bindings take precedence over other viewer tools during manual navigation. The editor keeps its own shortcuts, including arrows, Page Up/Down and Ctrl+S. Run `cargo test -p voxel-scene --lib input::tests` to check held actions, alternate keys, repeat events and runtime rebinding. Run `cargo test -p voxel-app --lib viewer::input::tests` to check physical control names, saved overrides and reserved keys. On Linux, `cargo test -p voxel-app --lib viewer::gamepad` checks stick scaling, trigger and D-pad mapping, and recentering after a focus change.

## Selecting and editing entities

Open the yard with `nix develop -c cargo run --release -p voxel-app -- --edit --scene yard`. In a running viewer, press **Tab** to release the pointer and pause the simulation. Left-click a placed model or a simulated body within 512 metres. Amber corner marks show its extent. The inspector shows its name, scene ID and world transform. Position is in metres and rotation is in degrees about X, Y and Z.

Click **Entities** or press **H** to browse the composed scene, including cameras, lights, particle or audio emitters, and inactive entities. Click a name to select it. The adjacent ID stays stable when the name or parent changes. Click **›** to browse a row’s children and **Up** to return to its siblings. The mouse wheel and arrow keys scroll, Page Up/Down move six rows, and Home/End jump to either end. **Find ID** or **Ctrl+F** accepts an exact scene ID. Press Enter to select it.

Click **New entity** in the hierarchy or press **N**. The new entity belongs to the parent shown in the list. From a selected entity’s inspector, **New child** creates a child of that selection. Choose a camera, point light, particle emitter or empty entity with the type arrows. Type a name, then press **Enter** or click **Create**. **Esc** cancels. Undo and redo restore the prior selection and the new entity’s persistent ID.

A new camera copies the current view’s position, direction, field of view and exposure, including while previewing another authored camera. The other types start two metres ahead of the current view. On a particle emitter, use the effect arrows or Up and Down to select a scene effect. Creating the first emitter in a scene without effects adds a small upward particle stream in the same undo step. **Ctrl+S** saves to the file shown in the panel.

Click **Duplicate** or press **Ctrl+D** to copy the selected entity and its children into the active authoring layer. The copy starts at the same pose under the same parent and is selected immediately. Each copied entity gets a new persistent ID. Joints inside the copy follow copied endpoints and keep their connections to bodies outside the branch.

Click **Delete** or press **Delete** to remove a branch owned by the active layer. If the branch contains inherited entities, the editor switches its root off in that layer. The hierarchy keeps the inactive rows and the source file keeps its definitions. The parent becomes selected after deletion. Each branch operation takes one undo step. Undo and redo also restore selection. **Ctrl+S** saves the result.

The editor updates affected rows directly when adding, duplicating, deleting or restoring Empty, non-spawn Camera, Point Light and placed model entities. A point light follows its resolved parent transform and keeps its authored position in the renderer’s light list across deletion and undo. Deleting a local leaf preserves the order of every other entity. Deleting an inherited leaf writes its enabled state in the active layer.

Placing a model checks its layer, source, transform and bounds before publishing geometry to a running viewport. Inactive entities and hidden layers have no visible instances. A model keeps its parent in the transform index even when its last sibling goes away. The final user of a model slot releases its grid and coarse levels. Another live instance or a retained undo pose can still own that data.

Run `cargo test --release -p voxel-app --lib structural_100k_profile -- --ignored --nocapture` to measure New, cancel, duplicate, delete and undo with selection and inspector drawing on 100,000 entities. The profile samples local deletion and undo near the beginning, middle and end of the authored order, plus an inherited leaf in the middle. Set `LV_STRUCTURE_FAMILY=32` to give the scene 3,125 families. Set `LV_STRUCTURE_LIGHTS=100` to exercise Point Light commands with a light every hundredth entity, or `1` to give all 99,999 non-spawn entities a light. Timings include the CPU command, selection, inspector refresh and overlay rasterization.

On a Ryzen 7 9800X3D, 100,000 rows with 1,000 active point lights took 0.25–0.42 ms median and up to 3.49 ms p99 for add, duplicate, delete and undo (100 samples per command). Full scene composition took 52.9–57.5 ms median for these commands before the change (60 samples per command). With 99,999 lights in 3,125 families, local delete and undo near the beginning of the file took 1.12 ms p99 each (120 samples).

Set `LV_STRUCTURE_MODELS=64` with `LV_STRUCTURE_FAMILY=32` to place a 1 m box at every 64th row and the three interior test positions. Set `LV_STRUCTURE_MODELS=1` to put the same model on every non-spawn entity. The test checks the number of changed boxes for each command. Set `LV_STRUCTURE_BRANCH=1` with a family size greater than one to measure duplicating, deleting and restoring a complete family in the middle of the layer. These tests exercise the CPU side of editing a scene with resident assets. They exclude opening files, streaming changed geometry and GPU rendering.

The release profile below used 100 samples per operation after one warm-up, four CPU cores, 100,000 rows in 3,125 families and the nearest-rank p99. The model sits at the same position on all pre-existing rows, so many instances share a single grid. The new model is placed at +2,000 km X and −2,000 km Z. A separate release build was running during the indexed tests.

| CPU command, p99 | Full composition, model every 64 rows | Indexed, model every 64 rows | Indexed, 99,999 models |
| --- | ---: | ---: | ---: |
| Add | 78.00 ms | 0.481 ms | 0.317 ms |
| Duplicate | 72.78 ms | 0.380 ms | 0.311 ms |
| Delete in middle | 73.01 ms | 0.739 ms | 0.732 ms |
| Undo middle deletion | 75.12 ms | 0.913 ms | 0.674 ms |
| Disable inherited model | 72.80 ms | 0.172 ms | 0.270 ms |
| Undo inherited change | 86.38 ms | 0.324 ms | 0.280 ms |

#### Changing a branch

Copies and removals of these entities can be applied in one batch. The engine resolves all parents, checks lights and prepares model grids before publishing. Undo restores the original row positions even when the children precede their parent or unrelated rows sit between them. An inherited branch can be switched off in the active layer. Children with their own disabled state remain disabled when that branch comes back. Custom reference rules, component limits, conflicting overrides, simulation components and mixed operations can require full composition.

The following measurements used four pinned CPU cores, 100 samples per operation and the same 100,000 rows. In the first two rows every 64th entity and three test positions have a model. The other rows use the named component on every non-spawn entity. The timings cover one command, its selection change, inspector refresh and overlay drawing. A newly loaded grid and renderer work are outside these measurements.

| Branch operation, p99 in ms | Copy | Delete | Undo delete | Disable inherited | Undo disable |
| --- | ---: | ---: | ---: | ---: | ---: |
| 32 rows, full composition | 70.52 | 72.32 | 74.19 | 79.09 | 80.21 |
| 32 rows, incremental, two runs | 0.21–0.22 | 0.48–0.49 | 0.58 | 0.07 | 0.17 |
| 32 point lights | 0.30 | 0.52 | 0.68 | 0.11 | 0.38 |
| 32 models | 0.42 | 0.52 | 0.76 | 0.10 | 0.35 |
| 256 models | 1.23 | 0.79 | 1.46 | 0.34 | 0.81 |
| 1,024 models | 4.16 | 1.80 | 4.27 | 0.96 | 1.68 |

The engine now reads each built-in component once when preparing a branch, then uses those checked values for both the renderer and the scene's entity store. A second series measured 200 samples per operation on 1,024-model branches among 99,999 models. The run order was old, new, new, old. All times below are CPU p99 in milliseconds with the same selection and UI work.

| Placement | Copy | Delete | Undo delete | Disable inherited | Undo disable |
| --- | ---: | ---: | ---: | ---: | ---: |
| Coincident, previous | 3.92 | 1.64–1.71 | 3.78–4.19 | 0.98–1.07 | 1.67–1.71 |
| Coincident, decoded once | 2.68–2.85 | 1.54–1.62 | 2.67–2.77 | 0.75 | 1.08–1.28 |
| Spread out, decoded once | 3.74 | 1.51 | 3.40 | 0.79 | 1.08 |

Use `LV_STRUCTURE_BRANCH=1 LV_STRUCTURE_MODELS=1 LV_STRUCTURE_FAMILY=1024 LV_STRUCTURE_SAMPLES=200` with the release test. Add `LV_STRUCTURE_GRID=1` for the final row. That case places families around (+2,000 km, −2,000 km) in X and Z with two-metre intervals between children, fractional offsets and eight yaw angles. These tests reuse small resident models. They measure an edit in isolation from the subsequent frame.

#### Attaching and detaching a branch

An editor command or a game can use `Scene::reparent_branch` and `Scene::apply` to change a hierarchy in one undo step. `ReparentMode::KeepLocal` preserves the offset, rotation and scale relative to the new parent. `KeepWorld` adjusts those fields to preserve the composed pose. Pass `None` as the parent to move the entity to the root.

```rust
let change = scene.reparent_branch(camera, Some(vehicle), ReparentMode::KeepWorld)?;
let undo = scene.apply(change)?;
let redo = scene.apply(undo)?;
```

Apply a prepared change before making other changes. The operation retains IDs, sibling order and the disabled state of individual children. A disabled parent also disables the attached branch. The engine checks for cycles, conflicting overrides, invalid lights and unusable model placements before publishing. Local positions use double precision. Turns and uniform scale retain the precision of the scene's single-precision representation.

Add `LV_STRUCTURE_REPARENT=1` to the branch profile to time the scene operation, selection refresh and inspector drawing for a translated parent. In 180 samples per operation with 1,024 spaced models and 100,000 rows, keeping world coordinates took 0.610 ms p99, with 0.576 ms for undo. Moving the models with the parent took 1.382 ms p99, with 1.438 ms for undo. For inherited branches the respective pairs were 0.440/0.409 ms and 1.149/1.136 ms. The latter mode invalidated both the old and new boxes of all 1,024 models. Voxel streaming and GPU costs follow on subsequent frames.

#### Point lights

Changing a point light updates its entry in the scene's light list. A parent transform updates its affected descendants in a single revision. Moving other effects, such as a particle emitter on that parent, still requires rebuilding their table. The scene checks every active light position before publishing any change.

`LV_HIERARCHY_LIGHTS=1 cargo test --release -p voxel-app --lib hierarchy_100k_profile -- --ignored --nocapture` exercises 99,998 lights. In four runs on the same four CPU cores in control, new, new, control order, an intensity edit and its undo including inspector refresh fell from 20.84–21.52 ms to 0.066–0.067 ms p99. A live parent transform moving two lights fell from 10.29–10.36 ms to 0.0099–0.0100 ms p99. Each operation had 256 samples. With a single light in the same number of entities, the edit and undo pair took 0.066 ms before and 0.059 ms after. These measurements end before renderer upload.

Batching the light indices reduced median undo time for a 256-light deletion from 1.63–1.64 to 1.04–1.05 ms in four alternating runs. The p99 ranges overlapped at 1.69–1.71 and 1.09–1.75 ms respectively. With simultaneous world generation and a release build the new p99 was 5.02 ms with a 10.49 ms maximum.

On the next rendered frame, an individual addition, removal or property change updates the affected branches of the light tree. A moving light is reinserted at its new position. Bulk changes and reordered lights rebuild the spatial tree. Each frame slot retains its encoded tree. The renderer writes changed leaves, affected ancestors and any rows shifted by a structural edit. A change of camera origin or buffer allocation refreshes the entire slot.

Moving a lamp refreshes direct light inside its previous and current ranges. Two 64-frame windows retain the swept bounds. A surface unseen for longer than that history receives a conservative refresh when it reappears. The sky and emissive samples survive the move. Changing between zero and one active lamp still resets the cache because the shader uses different surface keys. The [carried-light flight](../tools/measure/native-full-rate.md#carrying-a-point-light) measures continuous movement.

Run `cargo test --release -p voxel-engine --lib local_light_refresh_profile -- --ignored --nocapture` to measure the update and encoding into preallocated CPU memory. On the same CPU, across 120 alternating additions and removals, update plus first-slot encoding took 0.004 ms p99 at 1,000 lights, 0.043 ms at 10,000 and 0.181 ms at 99,999. The previous full rebuild and encoding took 11.10 ms p99 at 99,999. At that density, front insertions and removals took 0.623 ms p99, moving a light across the world took 0.667 ms, a radius and radiance edit took 0.171 ms, and changing one of 99,999 coincident lights took 0.690 ms. The mine benchmark measures the same operation through Vulkan frame completion. [Night mine measurements](../assets/scenes/night-mine/README.md).

Press **F** to frame the selected entity, including one hundreds of kilometres from the current view. For example, press **H**, **Ctrl+F**, enter the entity ID, press **Enter**, then **F**. The editor moves the camera so the object fits beside or below the inspector, keeping the current free-flight viewing direction. For an entity without geometry it frames a one-metre box around its world position. Framing while previewing an authored camera returns you to the editor camera.

Scene coordinates are in metres. The detailed voxel window follows the camera, and large landmarks can contribute to the skyline through the far window. In clear air at 1440p and 60° vertical FOV, a 512 m wide, 1,024 m tall tower covered 22 changed pixels at 204.8 km and eight at 409.6 km. Up close, the editor can address individual 6.25 cm voxels even at ±2,000 km. After saving and reopening, a Vulkan close-up there showed the same single-voxel outline as at the origin, including after moving the camera sideways by 6.25 cm. [World size and visibility checks](../TODO.md#editor-readiness-ledger).

An entity without visible geometry opens its components. For a placed model or simulated body, **Components** or **C** switches between component fields and its world transform. The component inspector shows the parent ID, defining scene file and composed field values, including defaults and stronger layer overrides. Use the chevrons or left/right keys to change component and scroll for additional fields. **H** returns to the selected entity’s siblings.

To edit a point light, select its **Light** component and click the colour, intensity or radius. The field editor shows the file that will receive the change. Type a value and click **Apply** or press **Enter**. The paused viewport updates its lighting. **Esc** discards the draft. Intensity is linear irradiance at one metre and zero switches the light off. Radius is a positive distance in metres. Colour accepts three non-negative linear RGB values (for example `1, 0.4, 0.1`) or an sRGB hex value such as `#FF8844`.

Each applied field takes one undo step. **Ctrl+S** saves the current layer’s opinion. Editing a light inherited from another file preserves its definition there. If a stronger layer already supplies the field, the inspector identifies that after applying the edit and continues displaying the composed value.

Terrain, voxel edits, and nearer objects occlude a selection. Click empty space to clear it. Press **Tab** to resume the viewer, or **Esc** to resume with the pointer released.

The arrow keys translate the selected entity along world X (left/right) and Z (up/down). Page Up and Page Down move it along Y. Each press moves one scene voxel. Hold Shift for 1 m. These edits change the authored transform, including when the selected body has moved in the simulation.

Click **Position (m)** in the transform inspector to type an absolute world X, Y and Z. For a placed asset, click **Rotation (°)** to enter XYZ Euler angles in degrees, or **Scale** to enter a positive uniform world scale. Separate coordinates with commas or spaces. **Enter** applies the field as one undo step and **Esc** cancels. The editor converts the world value back to the parent’s local coordinates in the active authoring layer. Position refers to the authored pivot, including for imported models. A simulated body’s draft opens at its authored position.

Use **Ctrl+Z** to undo, **Ctrl+Shift+Z** or **Ctrl+Y** to redo, and **Ctrl+S** to save the edited scene. The history stays available when switching between edit mode and the viewer in the same session.

Drag the coloured X, Y or Z square beside a selected object's bounds for continuous movement on that world axis. The model moves while the button is held. Its children, lights and emitters follow the transient pose. The voxel stream updates the old and new bounds. Releasing the left button applies the move as one undo step. Escape cancels a drag and keeps edit mode open. Leaving the rendered viewport, losing focus or resizing the window also cancels it.

Handles use the same 512-metre reach as picking. The viewer hides a handle when terrain, placed geometry or a simulated body blocks the view to its centre. Handles that fall behind the inspector, cross the viewport edge or point almost directly at the camera are hidden. The keyboard can still move the selection on those axes.

When a handle changes a large voxel grid, the editor keeps drawing the most recently prepared geometry while a worker builds the new pose and its coarse levels. Children follow their parent. Releasing the mouse commits the exact final pose, including when you press **Ctrl+S** immediately afterwards. The latest gesture can reuse its previous grids for undo and redo, with a 32 MiB allowance for dense voxel bytes. [Large-model measurements](../tools/measure/selected-drag.md#large-models-in-the-native-viewport).

Click **Assets** in the inspector or press **A** to open the scene’s model list. Click a model, then point at a voxel surface. The teal corners show the full size of the new model. Left-click to place it and select it, or press **Esc** to cancel. The clicked face supports floor, wall and ceiling placement. The model keeps its authored orientation and pivot, with its bounding box flush against that face. The reach is 512 m from the camera.

The list includes models inherited from other scene files. For example, open `yard-import` and choose `yard:arch` to place the MagicaVoxel import, or open `yard-mesh` and choose `yard:buttress` to place the mesh import. Click a model set to choose a member. Scroll the list or use the arrows, Page Up and Page Down. Enter chooses the top visible row.

**Layer** chooses the manual placement layer when the scene defines several. **File** shows which scene file will receive the entity. Each placement receives a persistent ID and takes one undo step. Press **Ctrl+S** to write it. In a procedural-only scene, click **Create placement layer**, then choose a model from the list. Creating the layer and placing the model are separate undo steps. Existing painted voxels continue to override placed models.

For a selected placed model, click **Move**, **Rotate** or **Scale** in the inspector, or press **W**, **E** or **R**. In Rotate mode the coloured X, Y and Z grips sit around the model’s authored pivot. The small arrow on each grip shows the drag direction for turning about that world axis. In Scale mode, drag the violet **S** grip diagonally outwards to enlarge the model or inwards to shrink it uniformly. Each 96 logical pixels along that diagonal doubles or halves its size. The model turns or scales in the viewport around its pivot. Release to apply one edit, or press Escape to cancel.

### Importing a source model

In Edit mode, press **A** for Assets, then **I** or **Import**. Type a path or drop a file onto the editor window. Relative paths start in the active authoring layer’s directory. Use `project://` for a path from the scene’s project root, such as `project://source models/door.obj`. Absolute paths work for external files. Left and Right choose the fallback scene material. Press **Enter** to convert, or **Esc** to cancel. Conversion and file writing run on a background thread.

| Input | Conversion |
| --- | --- |
| Single-grid MagicaVoxel `.vox` | One occupied source cell becomes one scene voxel. The fallback material supplies all occupied cells. |
| Wavefront `.obj` with optional `.mtl` | Coordinates are metres, and the scene voxel size sets the raster resolution. The importer builds a surface shell. Exact scene material names in `usemtl` retain their binding. Other faces use the fallback. Material libraries resolve beside the OBJ. |
| `<name>.import.ron` | Uses the recipe’s existing material mappings, source grid selection, pivot, OBJ voxel size and surface or solid fill. Its source path resolves beside the recipe. |

A successful import selects its model for surface placement. A scene without a manual placement layer offers **Create placement layer** first. Click a surface to place the model, then press **Ctrl+S** to save. The active authoring layer references `imports/<name>/model.lvm` relative to itself. A name or directory already in use receives a numeric suffix. The binary carries material names and the pivot, so reopening needs only the authored scene and the imported LVM.

Registration and placement are separate undo steps. Undo preserves the generated file for redo.

### Watching import sources

Open **Assets → Watch sources** or use `:watch`. The lower dock lists file
assets from the active scene. `:changes` opens just the ones that need
attention. A gold **~** on an asset tile means its source has changed. The
same mark in the Assets header opens the review list. On a wide dock the
right column lists the input files and short content hashes. **=** means
current, **~** means changed and **!** flags an unreadable file.

Use **j k**, **gg**, **G** or a count to move, **d** for changes only,
**l** to reveal the asset, **Enter** to reimport and **R** to relink.
**Esc** returns to Assets. A legacy recipe becomes tracked on the first
managed reimport. A direct GLB or WAV needs a managed import to keep
an independent copy of its last good revision.

The default `:watch notify` checks linked inputs on a background worker
while editing. **c** or `:checktime` forces a fresh hash even if the
filesystem kept the same metadata. `:watch off` disables checks. Press
**a** or use `:watch auto` to follow future saves in this document.
When an input change survives two checks, the editor imports the file
into the same writable layer as the current revision. It waits during
gestures and working drafts. Previously stale imports, other layers,
models baked into generation rules and edits made with outstanding redo
history stay available for manual review. A failed conversion preserves
the last good revision. A successful one takes one undo step. Save the
scene to persist it.

### Replacing a model

In Assets, select the model or scroll it to the first row. Press **R** or click **Reimport**. The form recalls the source file and fallback material. Press **Enter** to rebuild, or type or drop another file to relink. Older LVM files can use an adjacent `<name>.import.ron` recipe. For an LVM without a link or recipe, supply the source in the form.

The model keeps its name. Placed entities keep their IDs, transforms and parents. Rig parts use the new grid. **Ctrl+Z** and **Ctrl+Y** switch revisions, including the placement preview. Unchanged conversions add no history entry. A new revision lives under `imports/<name>-revN/` beside the target layer. Replacing an inherited model writes a layer override. The previous file stays available for other scenes and undo. Press **Ctrl+S** to save the reference. **I** still imports an independent asset.

The `model.source.ron` beside each generated model lists the source, fallback and file fingerprints. It tracks the recipe, geometry and referenced OBJ material libraries. Paths within a project move with it. Links to external files are absolute. Only authoring tools read this metadata. The runtime can load the generated LVM without source art. A failed conversion, cancellation or stale result leaves the active revision in place.

If a placement rule uses the model, reimport, undo and redo also rebuild the procedural world around the camera. Keep the original preview on screen while the worker builds both trees. Press **Esc** to cancel. The viewer uploads up to 1 MiB each frame and changes the active world and history together. It needs enough spare device memory to hold the replacement alongside the original. A rejected or cancelled rebuild leaves the current scene and undo history intact.

The replacement keeps unsaved terrain edits, the camera, animation time and the pose and velocity of intact authored rigid bodies. Contact and sleep state start fresh against the new terrain. Other transient simulation state, including anonymous bodies, starts over. Stop a running game session before replacing a world. Generated model sets have no source file to replace.

Tools can call `Scene::model_source`, `Scene::models_using_source` and `Scene::model_users` to inspect dependencies. The last query covers composed placements, procedural rules, rigs and actors, including disabled entities. Call `Scene::plan_model_import` or `Scene::plan_model_reimport` on the scene thread, `ModelImport::run` on a worker and `Scene::commit_model_import` on the scene thread. Keep the returned inverse for undo. Capture `Scene::import_catalog` on the authoring thread. `ImportScanner::check` can run on a worker and shares fingerprints between recipes. Standalone players do no source checks.

When `Scene::model_rule_layers` reports a dependency, use `Scene::plan_world_import` with the prepared import. Run `RebuildPlan::run` and `StagedScene::scene().build_voxels_at` on a worker. Prepare the new readers against that staged scene. Call `StagedScene::install_with` at the handoff, then replace the old readers and keep the inverse. Apply that inverse through `Scene::plan_world_change`. This path retains the original terrain stores. Changing the store layout is a separate operation.

### Rows of models

Run `voxel --edit --scene arcade` to try a gallery of 77 arches and one rotated entrance using the same imported model. In a copy of the project, change the palette mapping in `assets/scenes/yard-import/models/arch.import.ron` from `stone` to `tile`. Press **A**, **R**, then **Enter**. The columns and entrance should change together. Try undo and redo, then save and reopen.

```ron
"gallery": (is: Placed(models: ["arch"], by: Rule(kind: "core:array",
    with: (origin: (416, 128, 416), count: (11, 7), spacing: (16, 32))))),
```

`origin` gives the low corner in signed world voxels. Counts and positive spacing run along X and Z. Multiple models cycle along X from the beginning of each row. Arrays own one rule and share their models. Individual copies have no entity ID. Use manual placements or linked templates for independently editable objects. The far tree includes the rows in layer order and approximates coverage for dense cells. Visibility still depends on angular size, terrain and tree coverage.

## Sculpt authored voxels

In Edit mode, click **Brush B** or press **B**. Choose **Add** or **Carve**, then use the layer, material and size arrows. A scene without explicit voxel stores starts with its own **edits** layer. In a layered scene the strongest store is selected initially. Choosing a weaker store preserves stronger opinions above it.

Point at a world surface and click once per stamp. The mint outline shows the addition outside the clicked face. The coral outline shows the cut starting inside that face. Cubes are 1, 3, 7 or 15 voxels wide. The preview and stroke use the same signed voxel coordinates and the 512 m viewport picking reach. Opaque terrain and authored placed models provide surfaces. A nearer paused rigid body or animated limb blocks the brush.

**Ctrl+Z** reverses one click, **Ctrl+Y** reapplies it, and **Ctrl+S** writes the edited voxel stores. **B** or **Esc** closes the brush. The editor keeps brush history alongside entity edits.

The viewport computes moving brush previews on a single background worker. The outline appears when the exact result for the current pointer is ready. Clicking a completed outline reuses its terrain hit after checking current edits and occluders. Clicking before it appears resolves that ray immediately.

To measure moving-pointer costs on the authored Alpine scene, run `cargo test --release -p voxel-app --lib alpine_hover_latency -- --ignored --nocapture`. It compares 80 directions at spawn and 800 m above it, checking the exact result against a synchronous surface query. It reports UI submission and collection time, preview latency and the cached press time separately.

## Camera lenses and preview

In the docked editor use **Create → Camera** or `:new camera Terrace`
to capture the current viewport. `:child camera Terrace` creates the
camera under the selected parent. A green play triangle in the hierarchy
marks the camera used at the start of Play.

| Command | Action |
| --- | --- |
| `:pilot Terrace` | Look through Terrace. Use **V** in the Inspector or click **pilot** above the viewport to return. Moving in the viewport leaves the camera where it was. |
| `:align` or **Ctrl+Shift+F** | Copy the viewport pose and FOV to the selected camera. Exposure and local scale stay unchanged. |
| `:spawn` | Make the selected camera the Play camera, preserving both cameras' transforms. |
| `:shot` | Align and assign the Play camera as one undoable edit. |

Use the **View** component buttons for Pilot, Align and Set as Play.
Each command accepts a camera name or ID. Type `:pilot ` for a list.
Pilot a source camera, then type `:align Terrace` to copy that shot.
While piloting, lens edits update the image immediately.

In the compact viewer, select a camera in **Entities** and open its **View** component. Click `fov_deg` to set the vertical field of view in degrees, or `exposure` to set its linear brightness multiplier. **Enter** applies one field to the active authoring layer. **Esc** cancels the draft. Use **Ctrl+Z** and **Ctrl+Y** for undo and redo and **Ctrl+S** to save.

Click **Preview camera** or press **V** on the View component to look through that camera at its composed world transform. FOV and exposure edits, undo and redo update this view immediately. Click **Return to editor**, press **V** again or leave the component to restore the previous editor pose and the spawn camera’s exposure. Editing the spawn camera also updates the default lens used in free flight.

To verify camera cuts on a Vulkan device, run the headless regression from the workspace root. It changes FOV and exposure mid-cycle at 1/16 trace rate and compares all 16 sky pixel phases to the same view traced at full rate.

```sh
cargo test -p voxel-engine --test sparse_camera -- --ignored
```

## Graphics settings

Press **F3** to show frame performance and light ranges in Play or Edit. [HUD and debug drawing](overlay.md).

Press **F2** in play or edit mode. Click the arrows beside a setting to change it immediately. On the keyboard, use Up and Down to select a row and Left and Right to change it. **Esc** or **F2** closes the panel. **Save for next launch** writes the displayed choices to your user configuration. Closing without saving keeps them for the current session. In play mode, a project binding on F2 takes precedence. The panel is also available from edit mode.

**Pixels traced per frame** selects every pixel, a fixed fraction from 1/2 to 1/16, or adaptive tracing. Adaptive tracing starts at 1/8 or the **Minimum tracing** value, whichever traces more pixels. It can reach every pixel in a light scene. The minimum sets a quality floor even during sustained overload, so a high minimum can cost frame rate. Set `min_trace_rate` in the project's graphics settings to a fixed value from `Full` through `Sixteenth` (the default). This limit applies only to adaptive tracing. Every quarter second it checks recent frame times and estimates the cost of increasing the number of fresh rays using GPU timings. A sustained overload can lower the rate sooner. The target is adjustable in steps of ten. **Presentation** requests uncapped output, Mailbox or VSync. The panel shows the active Vulkan mode. Uncapped tries Immediate, then Mailbox, then FIFO. Mailbox falls back to FIFO when the display requires it. **Window** switches between windowed and borderless fullscreen.

VSync includes the wait for the display in the frame interval. With FIFO presentation, adaptive tracing uses GPU work to choose detail and allows for that wait. When the window system supplies no refresh rate, the viewer estimates it from regular intervals with substantial GPU idle time. FPS reports always include the wait. A 60 Hz VSync session can show at most 60 frames per second.

A project can supply its initial values in `project.ron`. For example, this project requests quarter-rate tracing with Mailbox.

```ron
(format: 1, name: "my-game", cache: ".cache", scenes: "scenes",
 graphics: (trace_rate: Quarter, target_fps: 250.0, presentation: Mailbox, fullscreen: false))
```

Projects without a graphics section keep the existing defaults of adaptive tracing at a 280 fps target, uncapped presentation and a window. Saved preferences are stored under `$XDG_CONFIG_HOME/longvoxel/<project-key>/graphics.ron`, or `~/.config/longvoxel/<project-key>/graphics.ron`. The key identifies the project's canonical folder. The viewer logs the full path on save.

A launch flag overrides its corresponding setting. Use `--no-cb` for every pixel, `--half`, `--quarter`, `--eighth` or `--sixteenth` for a fixed fraction, or `--floor 250` for adaptive tracing. `--fullscreen` and `--windowed` override the window mode. Timed `--bench` flights use the project defaults and explicit flags, so personal preferences do not affect benchmark comparisons.

The viewer uses the physical pixels of the window by default. Tiling, resizing, changing display scale or switching monitors updates the world viewport, history and streaming detail. Editor docks take their space out of this viewport. `--width` and `--height` request an initial size and set the initial terrain generation detail. The compositor determines the actual window size. To keep a specific world resolution for comparison, add `--fixed-resolution` and both dimensions. The viewer fits the fixed canvas into the window. Headless captures already use the requested dimensions.

The tracing fraction controls how many pixels receive **new rays** in each frame. The reconstruction keeps a full viewport of color and depth at every fraction. For comparisons, check both the logged `world` dimensions and the `BENCH rate` distribution. `BENCH internal` reports the reciprocal of the 99th percentile frame time as the 1% low. The separate mean of the slowest 1% includes the full duration of each hitch in that tail.

The optional `--beam` pre-pass finds an empty radius around the current camera in the uploaded near tree. Rigid rays can start inside that radius. An eye near occupied cells or a tree boundary may gain little. Sway rays keep their usual start, and far-tree handoff limits the radius. The renderer bypasses the query under water, in the far-only debug view and when one pixel’s LOD footprint reaches a voxel at a distance of one voxel. The option is off by default. Run the thin-post Vulkan regression with `cargo test -p voxel-scene --test beam -- --ignored`.

### Starting with limited graphics memory

The interactive streaming editor and viewer check the device-local heap before loading the procedural world. They read 56 bytes from each available near and far cache to determine its geometry size. The startup estimate accounts for lighting and liquid buffers, 176 bytes per tile-rounded pixel for render targets, shared ray lists and presentation, plus headroom for transient allocations. It also includes the actor library and its coverage buffers when present. Where monitor information is available, native windows reserve space for growth up to a larger display. The renderer can reuse that capacity while drawing only the active rectangle.

When the full roots fit, the viewer opens them. When they exceed the remaining budget, it starts at the ordinary quick generation cut (4× by default) and doubles the factor if the measured result still needs too much space. Further cuts keep the same near and far window extents, camera, authored placement and edit sources, and 6.25 cm Alpine voxel scale. The streamer refines toward the original generation angle as its fixed node and material capacities permit. The startup log reports the selected cut, resident geometry and reserved capacity. Under sustained pressure some regions stay coarser. New pressure-only roots live in the project cache’s `.stream-start` subdirectory, with two retained per scene and tree kind, so multiple coarse attempts preserve the ordinary full caches.

`--full-start`, disabled streaming and timed benchmark flights keep their requested initial geometry. When the driver reports less memory than that geometry plus rendering would require, these paths attempt the full allocation, leaving room for a small replacement if the heap permits. An allocation error gives the node and material counts and requested internal resolution. On a device without `VK_EXT_memory_budget`, startup follows the ordinary cache and capacity policy.

An RTX 2080 SUPER with 1.24 GB reported free opened the default Alpine editor at 2560×1440 in a private window. The full cached roots required 3.39 GB. At 4× the roots still occupied 0.27 GB. At 8× they occupied 0.09 GB and the streamer received 0.11 GB total. Its first streaming report recorded 40,221 refinements and 33,135 pending under the cap. The detailed and far windows stayed 65.536 km and 4,194.304 km wide respectively. This is a startup and streaming-capacity measurement. Full-quality frame-rate gates use the strict startup path.

Image allocation failures report the target name, extent, pixel format and available device memory. A Vulkan test requested a 4 GiB render target with 1.24 GB free. After the allocation failed, the same device uploaded a cloud volume and created a depth target. Destroying both restored the original allocation count.
