# Inspecting a scene

In the normal viewer, **F6** switches between flying and walking. While walking, **WASD** moves along the ground, **Shift** runs and **Space** jumps. The player is 0.625 m wide and 1.75 m tall, with an eye height of 1.625 m. Walls, floors and ceilings use the scene's solid voxel materials. Liquids and foliage with no collision allow passage. Start walking from a camera position with room for the player. Entering the editor returns navigation to flight.

Open the yard with `nix develop -c cargo run --release -p voxel-app -- --edit --scene yard`. In a running viewer, press **Tab** to release the pointer and pause the simulation. Left-click a placed model or a simulated body within 512 metres. Amber corner marks show its extent. The inspector shows its name, scene ID and world transform. Position is in metres and rotation is in degrees about X, Y and Z.

Terrain, voxel edits, and nearer objects occlude a selection. Click empty space to clear it. Press **Tab** to resume the viewer, or **Esc** to resume with the pointer released.

The arrow keys translate the selected entity along world X (left/right) and Z (up/down). Page Up and Page Down move it along Y. Each press moves one scene voxel. Hold Shift for 1 m. These edits change the authored transform, including when the selected body has moved in the simulation.

Use **Ctrl+Z** to undo, **Ctrl+Shift+Z** or **Ctrl+Y** to redo, and **Ctrl+S** to save the edited scene. The history stays available when switching between edit mode and the viewer in the same session.
