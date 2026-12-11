# Rigid voxel characters

For direct rendering of skinned GLB files see [mesh actors](mesh-actors.md).

Open the maintenance worker with `voxel --view --scene walker`. The actor wears an orange helmet, a cyan visor and a backpack. Its 16 articulated parts reuse 11 voxel grids. The scene has no physics simulation. The same body renderer draws its moving limbs, shadows and reflections.

A scene’s `rig` table defines parts and clips. Each part names an existing `model`, including an imported voxel grid or a named member of a generated model set. The parent part precedes its children. The part’s `at` is the location of its joint in metres relative to the parent joint. A root joint is relative to the actor’s transform. `pivot` gives the joint’s position in the model grid, in voxels. Omitting it uses the original asset pivot. The optional rest rotation uses the ordinary scene rotation format.

A clip declares its duration in seconds and whether it loops. Each track names a part and contains strictly increasing keys. A key provides its time, an optional joint translation in metres and an optional rotation relative to the rest orientation. Translation interpolates linearly. Rotation uses shortest-arc spherical interpolation. An unkeyed part keeps its rest transform. Looping tracks interpolate from the last key through the seam to the first. For an exact repeating pose, matching keys at both ends of the duration should have the same transform.

Attach the rig to an entity with `"Animated": (rig: "worker", clip: "march", grounded: true)`. Components also accept `phase_s` and `speed`, including negative speed. The entity’s world transform places and orients the actor. Native voxel parts use unit entity scale. `grounded` translates the posed rig vertically until its lowest occupied voxel touches the plane at the entity’s Y coordinate. A game can place this plane at its character controller’s feet as the character walks.

Call `Scene::animations()` to compile the current actors and deduplicate their voxel grids. Keep the result and a scratch `Vec<Piece>`. Set an actor’s `root`, `clip`, `phase_s`, `speed` or `enabled`, then call `pose(seconds, &mut pieces)` each frame. The editor synchronizes copied, deleted and restored actors using the loaded rigs. Rebuild the collection after changing rig or model definitions or introducing a previously unloaded rig. `Animations::bounds` combines the current part bounds by entity. `pick` returns the nearest nonempty material, entity, part and distance on a world-space ray. `part_name` resolves its authored name. Coordinates stay in double precision until the draw list subtracts the camera position.

In the viewer, Tab freezes animation on the last displayed pose. Click a visible limb to select its scene entity and outline its posed bounds. Terrain, placed models and simulation bodies can occlude limbs. The entity hierarchy selects the same actor. Returning to play resumes the clip from its frozen time.

To inspect a fixed pose, render two timestamps with the same camera and frame count.

```sh
cargo run -p voxel-app -- --scene walker --no-sim --frames 24 --animation-time 0 --out first.png
cargo run -p voxel-app -- --scene walker --no-sim --frames 24 --animation-time 0.5 --out stride.png
cargo test -p voxel-scene --test animation
cargo test --release -p voxel-scene --test animation measure_rigid_pose -- --ignored --nocapture
```

The fixture is in [walker.scene.ron](../assets/scenes/walker/walker.scene.ron).
