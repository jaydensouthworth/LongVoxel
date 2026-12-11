# Inspecting a scene

In the normal viewer, **F6** switches between flying and walking. While walking, **WASD** moves along the ground, **Shift** runs and **Space** jumps. The player is 0.625 m wide and 1.75 m tall, with an eye height of 1.625 m. Walls, floors and ceilings use the scene's solid voxel materials. Liquids and foliage with no collision allow passage. Start walking from a camera position with room for the player. Entering the editor returns navigation to flight.

While grounded, the player climbs a voxel riser when there is room for the full body above it and solid footing on the tread. Short downward steps keep the player grounded. Steeper drops use gravity. The default maximum rise or drop is 0.25 m (four voxels). Set `--walk-step-m 0.0625` to allow one voxel, or `--walk-step-m 0` to turn automatic stepping off. Games can set `Character::max_step_m` directly.

Open the authored stair fixture with `voxel --view --scene crates/voxel-scene/tests/data/stairs/stairs.scene.ron`. Press **F6** and hold **W** to climb four 6.25 cm risers, descend and reach the wall.

Open the yard with `nix develop -c cargo run --release -p voxel-app -- --edit --scene yard`. In a running viewer, press **Tab** to release the pointer and pause the simulation. Left-click a placed model or a simulated body within 512 metres. Amber corner marks show its extent. The inspector shows its name, scene ID and world transform. Position is in metres and rotation is in degrees about X, Y and Z.

Terrain, voxel edits, and nearer objects occlude a selection. Click empty space to clear it. Press **Tab** to resume the viewer, or **Esc** to resume with the pointer released.

The arrow keys translate the selected entity along world X (left/right) and Z (up/down). Page Up and Page Down move it along Y. Each press moves one scene voxel. Hold Shift for 1 m. These edits change the authored transform, including when the selected body has moved in the simulation.

Use **Ctrl+Z** to undo, **Ctrl+Shift+Z** or **Ctrl+Y** to redo, and **Ctrl+S** to save the edited scene. The history stays available when switching between edit mode and the viewer in the same session.

Drag the coloured X, Y or Z square beside a selected object's bounds for continuous movement on that world axis. The outlined bounds and inspector preview the new position. Releasing the left button applies the move as one undo step. Escape cancels a drag and keeps edit mode open. Leaving the rendered viewport, losing focus or resizing the window also cancels it.

Handles use the same 512-metre reach as picking. The viewer hides a handle when terrain, placed geometry or a simulated body blocks the view to its centre. Handles that fall behind the inspector, cross the viewport edge or point almost directly at the camera are hidden. The keyboard can still move the selection on those axes.

Click **Assets** in the inspector or press **A** to open the scene’s model list. Click a model, then point at a voxel surface. The teal corners show the full size of the new model. Left-click to place it and select it, or press **Esc** to cancel. The clicked face supports floor, wall and ceiling placement. The model keeps its authored orientation and pivot, with its bounding box flush against that face. The reach is 512 m from the camera.

The list includes models inherited from other scene files. For example, open `yard-import` and choose `yard:arch` to place the MagicaVoxel import, or open `yard-mesh` and choose `yard:buttress` to place the mesh import. Click a model set to choose a member. Scroll the list or use the arrows, Page Up and Page Down. Enter chooses the top visible row.

**Layer** chooses the manual placement layer when the scene defines several. **File** shows which scene file will receive the entity. Each placement receives a persistent ID and takes one undo step. Press **Ctrl+S** to write it. In a procedural-only scene, click **Create placement layer**, then choose a model from the list. Creating the layer and placing the model are separate undo steps. Existing painted voxels continue to override placed models.
