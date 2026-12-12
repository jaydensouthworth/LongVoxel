# Rigid voxel characters

For direct rendering of skinned GLB files see [mesh actors](mesh-actors.md).

## Changing an actor's motion

Voxel rigs and skinned meshes share `animation::Playback`. Pass an
entity ID, a destination clip, the current game time and the fade length
to `crossfade`. The two calls below are independent examples.

```rust
use voxel_scene::animation::Playback;

walkers.crossfade(worker, Playback::new("march"), now_s, 0.20)?;
let glance = Playback {
    looping: Some(false),
    ..Playback::new("look")
};
couriers.crossfade(fox, glance, now_s, 0.35)?;
```

Call `pose` with the same clock. The destination starts at its requested
`phase_s` when the fade begins. The lower-level actor field of the same
name is an offset from game time zero. A negative speed plays backwards.
Zero speed holds a pose. By default voxel clips use their authored loop
setting and GLB clips repeat. An empty GLB clip name selects the rest
pose. A duration of zero cuts immediately.

Both clips advance during the fade. Local translations and scales blend
linearly. Rotations follow the shortest arc. Parent transforms, grounding,
bounds and picking all use the resulting pose. Requesting a third clip
mid-fade freezes the current local pose as the outgoing side. The actor
can keep walking through the world while that pose fades out.

The last transition can be sampled backwards. Once replaced, the old
transition is gone. Gameplay transitions live in the actor table.
Reloading instances from the scene restores authored playback. A game
can save the serializable `Playback` requests and the times it issued them.

On the Ryzen 7 9800X3D, two release runs of 256 couriers measured the
following CPU costs for producing the joint palettes and bounds. Each
row used 1,500 measured poses after 100 warmups. GPU drawing is separate.

| Motion | Median ms | p99 ms |
| --- | ---: | ---: |
| Stride | 0.131–0.132 | 0.161–0.174 |
| Stride to look | 0.243–0.244 | 0.255–0.276 |
| Interrupted fade | 0.187–0.188 | 0.199–0.221 |
| Stride after the fade | 0.132 | 0.139–0.164 |

Run `cargo test --release -p voxel-scene --test mesh measure_crowd_blending -- --ignored --nocapture`
to repeat. The Vulkan check also interrupts a blend at both signed
2,000 km sites. The palette and visible pose stay unchanged at that instant.

## Root motion

A game can take its movement from a clip and still let a controller
decide how far to move. Put `RootMotion` beside `Animated` or
`MeshActor`. This example uses the [courier](../assets/scenes/courier/courier.scene.ron).
Its `travel` clip advances along local +X at 1.5 m/s.

```ron
"MeshActor": (mesh: "fox", clip: "travel"),
"RootMotion": (joint: "Pelvis", channels: Horizontal),
```

Choose a named rig part or a uniquely named active GLB node. Its parents
contribute to the motion. `Horizontal` extracts X and Z displacement.
`Planar` also extracts yaw about +Y. `Translation` takes the vertical
displacement as well as X and Z, and `Rigid` takes all translation and
rotation. Scale changes remain in the skeleton. On a looping travel
track, put explicit keys at zero and the clip duration so the distance
per stride is unambiguous. Use an ordinary in-place clip for an actor
that only sways from side to side.

For a freely moving actor the fixed-tick update is short.

```rust
let id = couriers.actors[i].id;
let step = couriers.root_delta(id, previous_s, now_s)?;
let proposed = step.apply(couriers.actors[i].root)?;
couriers.actors[i].root = proposed;
```

A controller can sweep from the current position to `proposed.at` and
keep just the accepted displacement. Store the result in the game's
state. Interpolate between accepted transforms at render time. The
binding removes the extracted motion from the pose before picking,
grounding and drawing, even when a wall blocks the entire step. In a
preview without gameplay movement the actor will walk in place.

Both `Animations` and `Meshes` accept the same calls. Use
`root_deltas(previous_s, now_s, &mut moves)` to visit all enabled
bindings in one pass. `set_root_motion(id, None)` restores the full
authored pose. Sampling is independent of frame count, supports reverse
playback, and composes turning strides across loop seams. During a fade,
the blend uses cumulative travel since the transition and the average
weight of the ramp. This gives exact distances for constant straight
speeds and interpolates travel on curved tracks. Interrupting a fade
freezes the outgoing pose and its motion.

## Animation events

Give a clip named markers for game code to read on its fixed clock.
Markers run independently of the camera, renderer and pose sampling.
[Walker](../assets/scenes/walker/walker.scene.ron) puts them directly in
its `march` clip. [Courier](../assets/scenes/courier/courier.scene.ron)
uses the `mesh` definition to attach markers to the GLB's named clips.

```ron
"mesh": {"fox": (file: "courier.glb", markers: {
    "stride": [(t: 0.30, name: "foot.left"), (t: 0.90, name: "foot.right")],
})},
```

Use nonempty names and times in increasing order, including either
endpoint. Equal times retain their authored order. Loading rejects unknown
GLB clip names, nonfinite times and times beyond a clip's duration.

```rust
use voxel_scene::animation::Events;

let mut events = Events::new(4096);
game.advance(elapsed, |_, tick, _| {
    for event in events.for_tick(tick, Some(&walkers), Some(&couriers))? {
        if event.name.starts_with("foot.") && !event.reverse {
            contacts.push((event.actor, event.at_s));
        }
    }
    Ok(())
})?;
```

Pass `None` for an unused actor type. The result borrows reusable storage.
It merges both sets by game time, then stable entity ID and actor type.
Each crossing includes its clip, marker name, game and clip time,
direction, signed cycle number and current actor root. See
[footsteps](audio.md#overlapping-effects-and-footsteps) for spatial sounds. Collect once per fixed update.
Rendering the same pose again cannot cause another sound or interaction.

Use `between(from_s, to_s, voxels, meshes)` to query any interval. It
excludes the departure instant and includes the arrival instant in either
direction. A marker at zero fires upon reaching zero or wrapping. If a
loop names both endpoints, both fire at the seam in playback order.
Held poses, disabled actors and the GLB rest pose produce no events.
Query up to a switch before calling `crossfade`. Only the new clip
contributes events after a switch, even during an interrupted blend.

The argument to `Events::new` limits crossings per query. A long seek
that exceeds the budget returns an error with no partial result.
Split that interval to replay all crossings, or seek the game clock
without collecting if the player is skipping ahead.

Two release runs on the Ryzen 7 9800X3D queried 1,024 couriers over
3,000 fixed ticks after 300 warm-up ticks. Collecting and ordering
contacts took 22.0–36.3 µs p99 with staggered strides and 41.7–43.7 µs
p99 with all feet landing together. These figures exclude posing,
rendering and audio.

```sh
cargo test -p voxel-scene --test animation_events
cargo test --release -p voxel-scene --test animation_events measure_crowd_contacts -- --ignored --nocapture
```

## Moving object frame cost

The renderer sorts compact distance keys and keeps the nearest 4,096
moving voxel instances. Equal distances preserve submission order.
Every admitted instance gets a unique lighting slot. If two entity IDs
alias the same preferred slot the nearer object keeps it and the other
gets an unused slot. Changed poses receive priority for the 24 lighting
updates per frame. Within each priority group the oldest update comes
first and distance breaks ties.

An identical list of camera-relative instances reuses the previous
bounding tree. The renderer tracks uploads for each of the two frame
slots independently. A change to sun direction refreshes the shadow
candidates. A model or prefab replacement invalidates cached geometry.
The lighting queue continues to advance even while the viewport is paused.

On a Ryzen 7 9800X3D core the CPU test measured the following microsecond
costs for ordering, building bounds, finding shadow candidates and choosing
lighting updates. The moving case changes one pose each frame. Each
measurement includes 400 frames after 50 warmup frames. GPU work, writing
the mapped buffers and simulation are outside the timer.

| Voxel instances | Moving median | Moving p99 | Stationary median | Stationary p99 |
| ---: | ---: | ---: | ---: | ---: |
| 1 | 0.05 | 0.06 | 0.03 | 0.04 |
| 128 | 11.84 | 13.24 | 1.40 | 1.43 |
| 4,096 | 959.09 | 1,012.42 | 40.65 | 48.70 |

Run `cargo test -p voxel-engine --lib bodies::order -- --ignored --nocapture --test-threads=1`
to measure CPU preparation and the narrower distance sort and lighting
queue check.

## Voxel rigs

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
