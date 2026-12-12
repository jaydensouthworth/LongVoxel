# Skinned characters and low-poly props

Run `voxel --view --scene courier` to see a GLB character in a voxel
world. Tab pauses the current pose. Click a visible face to select the
character, use Ctrl+D to copy it, move it with the arrow keys, then use
Ctrl+Z to undo. The actor and its copy refer to the same asset.
The stride clip carries two [footstep markers](voxel-animation.md#animation-events)
that game code can query on the fixed clock.

For a reproducible frame run the following command.

```sh
voxel --scene courier --no-sim --full-start --frames 32 \
  --animation-time 0.32 --width 1024 --height 640 --out courier.png
```

The [sample scene](../assets/scenes/courier/courier.scene.ron) includes
a floor, camera and sun. Its [generator](../assets/scenes/courier/make_courier.py)
uses only the Python standard library and rebuilds the supplied
`courier.glb`. The model has 898 vertices, 1,540 triangles, 15 joints,
a tail with blended weights and three clips, `stride`, `look` and `travel`.
Use [root motion](voxel-animation.md#root-motion) to drive a controller
from the moving clip while retaining vertical bob and limb motion.

## Authoring

Put a named mesh in the definition table. Resolve its file relative to
the layer that defines it. A static prop can omit the clip. Multiple
instances may have different transforms, clips, phases and speeds.

```ron
defs: {
    "mesh": {"fox": (file: "courier.glb")},
},
entities: [
    (id: "courier", parts: {
        "Transform": (at: (32, 8, 32), rot: Yaw(22.5)),
        "MeshActor": (mesh: "fox", clip: "stride", phase_s: 0.3,
                      speed: 1.0, looping: true),
    }),
],
```

The rest pose is the default. With a clip, playback uses
`phase_s + seconds * speed`. The default phase is zero, speed is one
and clips loop. Negative speeds play backwards. Set `looping: false`
to hold the first and last keys outside the clip. Name the animation
in the exporter, or use `clip0`, `clip1` and so on for unnamed
animations. A missing clip produces a loading error.

Use binary glTF 2.0 with one embedded buffer, metres and Y up. The
loader follows the default scene or the first scene. Export triangles
and opaque materials using base colour factors, vertex colours
(`COLOR_0`) or both. The shader combines them in linear RGB and computes
flat normals from the deformed faces. Skins use one set of up to four
weights and joint indices per vertex. Translations, rotations and scales
support step, linear and [cubic spline interpolation](https://registry.khronos.org/glTF/specs/2.0/glTF-2.0.html#interpolation-cubic).
The loader rejects external buffers, textures, sparse accessors, morph
targets and required extensions. Per-file limits include 128 MiB of GLB
data, two million expanded vertices and six million triangle indices.

## Runtime

1. Call `Scene::meshes()` and keep the result. Use `assets()` in order
   to install each asset's `geometry()` together with `joint_count()`
   in `HeadlessRenderer::set_meshes` or `BodyRenderer::set_meshes`.
   This step can wait for the GPU. Repeat it when replacing assets or
   increasing palette capacity.
2. Update actor roots and playback through `actors_mut()`. Keep a
   `Poses` scratch buffer and call `meshes.pose(seconds, eye, &mut poses)`
   with the current camera's double-precision position. Each instance
   gets a palette of camera-relative joint matrices. Instances of one
   asset share a draw.
3. Submit `poses.frame()` every frame. The headless path consumes the
   frame once. Use `set_mesh_frame` again for a stationary pose. In a
   window use `upload_meshes` after that frame slot's fence has completed.
   When driving Vulkan directly, call `mesh_frame_submitted(parity)`
   immediately after a successful submission on the render queue and
   before recording another frame. Skip that call if recording or
   submission fails. Without confirmation the next build starts fresh.
4. Use the same poses for bounds and `Meshes::pick`. The hit reports the
   entity, triangle, distance and normal. Re-evaluate poses after an edit.
   `try_sync_with_capacity` reuses existing geometry when the asset set
   and available palette space permit it.

Terrain and voxel bodies occlude the character. Its direct lighting
includes sky, sun and local point lights. When the sun is up a 1024²
local depth map casts shadows on the terrain, voxel bodies and the
characters themselves. Nearby voxel bodies can block sun and point
lights reaching a character. A world-aligned cube extending 48 m from
the eye on each axis bounds the actors used to size the projection.
Widely spaced characters share the available shadow resolution.

Mesh and voxel actors share a floating-point depth buffer. It stores
the near distance divided by forward distance, preserving precision for
closely spaced surfaces far from the camera. When the mesh draw ends
the pass and there are no later depth readers, early depth tests skip
lighting hidden fragments. A gas overlay needs the final visible depth,
so those frames use late tests to keep discarded fragments out of the
buffer.

Water reflections use the current joint palette. The closest character
or voxel body can appear in the water if the terrain leaves the path
clear. Opaque meshes cast point-light shadows on the ground, moving
voxel bodies and other meshes. The light segment ends at the lamp, so
moving a character beyond the lamp restores the light.

The portable renderer sorts triangles once per asset. Each frame it
updates the bounds of those triangles on the GPU after skinning. The
triangle scratch buffer normally holds up to 64 MiB and can grow to fit
a single larger mesh within the device limit. A character that does
not fit uses direct intersections against the same skinned triangles.
This keeps the image complete, but large crowds under lamps or reflected
in water can exceed a 4 ms frame.

Devices with Vulkan inline ray queries can traverse those same triangles
in hardware. Each actor contributes one geometry to a bottom-level
acceleration structure. A single identity instance keeps positions
relative to the camera. Changing joint poses updates the structure in
place. Changing the ordered list of meshes rebuilds it. The renderer
checks the requested build and scratch sizes against the device limits
and a shared 192 MiB allowance. If a device reports a memory budget, the
allowance is also capped at one eighth of its remaining memory. The
portable renderer handles frames that exceed either limit. Set
`LV_NO_MESH_RT=1` to use the portable path for comparison.

The mesh is a visual and picking component. Use gameplay collision
shapes separately. Textured materials remain open.
See [changing an actor's motion](voxel-animation.md#changing-an-actors-motion)
for interruptible blending between named clips and the rest pose.

## Checks

```sh
cargo test -p voxel-scene --test mesh
cargo test -p voxel-app --bin voxel mesh_picking_follows
LONGVOXEL_VALIDATE=1 cargo test -p voxel-scene --test mesh_render --test body_reflections -- --ignored --nocapture --test-threads=1
```

Set `LV_MESH_IMAGES` to a directory to keep the Vulkan test frames.
The test compares the same pose with and without its shadow map, moves
the pose, removes it, places a moving voxel box in front and behind,
edits a half-height wall and switches on a local light at night. Both
sites use the same relative camera at opposite signed coordinates
2,000 km from the origin on X and Z.
The pool test checks motion, removal, voxel occlusion and the same
pose after filling the temporary buffer. The point-light test moves a
caster beside and behind the light for all three receiver types.
Two cards one voxel apart must show the nearer colour in both draw
orders at 64 m, 4,096 m and 200 km. The test puts the camera above the
atmosphere so that scattering cannot hide an error. It also places
gas between two nearby cards and checks which one it obscures.

For repeatable crowd measurements run the following from the project
root with a release build. Use a new directory for each run.

```sh
python3 tools/measure/mesh_crowd.py /tmp/courier-perf --counts 1 64 256
```

The script saves scenes, frame images, launch logs and GPU timestamps.
It reports the median and p99 after 32 warmup frames. Use the
[native fullscreen flight](../tools/measure/native-full-rate.md)
for end-to-end frame intervals.
