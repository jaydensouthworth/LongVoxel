# Inspecting a scene

In the normal viewer, **F6** switches between flying and walking. While walking, **WASD** moves along the ground, **Shift** runs and **Space** jumps. The player is 0.625 m wide and 1.75 m tall, with an eye height of 1.625 m. Walls, floors and ceilings use the scene's solid voxel materials. Liquids and foliage with no collision allow passage. Start walking from a camera position with room for the player. Entering the editor returns navigation to flight.

Open the yard with `nix develop -c cargo run --release -p voxel-app -- --edit --scene yard`. In a running viewer, press **Tab** to release the pointer and pause the simulation. Left-click a placed model or a simulated body within 512 metres. Amber corner marks show its extent. The inspector shows its name, scene ID and world transform. Position is in metres and rotation is in degrees about X, Y and Z.

Click **Entities** or press **H** to browse the composed scene, including cameras, lights, particle or audio emitters, and inactive entities. Click a name to select it. The adjacent ID stays stable when the name or parent changes. Click **›** to browse a row’s children and **Up** to return to its siblings. The mouse wheel and arrow keys scroll, Page Up/Down move six rows, and Home/End jump to either end. **Find ID** or **Ctrl+F** accepts an exact scene ID. Press Enter to select it.

An entity without visible geometry opens its components. For a placed model or simulated body, **Components** or **C** switches between component fields and its world transform. The component inspector shows the parent ID, defining scene file and composed field values, including defaults and stronger layer overrides. Use the chevrons or left/right keys to change component and scroll for additional fields. **H** returns to the selected entity’s siblings.

Terrain, voxel edits, and nearer objects occlude a selection. Click empty space to clear it. Press **Tab** to resume the viewer, or **Esc** to resume with the pointer released.

The arrow keys translate the selected entity along world X (left/right) and Z (up/down). Page Up and Page Down move it along Y. Each press moves one scene voxel. Hold Shift for 1 m. These edits change the authored transform, including when the selected body has moved in the simulation.

Use **Ctrl+Z** to undo, **Ctrl+Shift+Z** or **Ctrl+Y** to redo, and **Ctrl+S** to save the edited scene. The history stays available when switching between edit mode and the viewer in the same session.

Drag the coloured X, Y or Z square beside a selected object's bounds for continuous movement on that world axis. The outlined bounds and inspector preview the new position. Releasing the left button applies the move as one undo step. Escape cancels a drag and keeps edit mode open. Leaving the rendered viewport, losing focus or resizing the window also cancels it.

Handles use the same 512-metre reach as picking. The viewer hides a handle when terrain, placed geometry or a simulated body blocks the view to its centre. Handles that fall behind the inspector, cross the viewport edge or point almost directly at the camera are hidden. The keyboard can still move the selection on those axes.

Click **Assets** in the inspector or press **A** to open the scene’s model list. Click a model, then point at a voxel surface. The teal corners show the full size of the new model. Left-click to place it and select it, or press **Esc** to cancel. The clicked face supports floor, wall and ceiling placement. The model keeps its authored orientation and pivot, with its bounding box flush against that face. The reach is 512 m from the camera.

The list includes models inherited from other scene files. For example, open `yard-import` and choose `yard:arch` to place the MagicaVoxel import, or open `yard-mesh` and choose `yard:buttress` to place the mesh import. Click a model set to choose a member. Scroll the list or use the arrows, Page Up and Page Down. Enter chooses the top visible row.

**Layer** chooses the manual placement layer when the scene defines several. **File** shows which scene file will receive the entity. Each placement receives a persistent ID and takes one undo step. Press **Ctrl+S** to write it. In a procedural-only scene, click **Create placement layer**, then choose a model from the list. Creating the layer and placing the model are separate undo steps. Existing painted voxels continue to override placed models.

For a selected placed model, click **Move**, **Rotate** or **Scale** in the inspector, or press **W**, **E** or **R**. In Rotate mode the coloured X, Y and Z grips sit around the model’s authored pivot. The small arrow on each grip shows the drag direction for turning about that world axis. In Scale mode, drag the violet **S** grip diagonally outwards to enlarge the model or inwards to shrink it uniformly. Each 96 logical pixels along that diagonal doubles or halves its size. The inspector and outlined voxel bounds preview the result. Release to apply one edit, or press Escape to cancel.
