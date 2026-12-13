# Light on built surfaces

Use a finish on an opaque material to pick up colour from nearby sunlit surfaces. Both `roughness` and head-on reflectance `f0` take values from zero to one. Start with high roughness on lime and unpolished stone. A lower roughness on damp paving or varnished wood concentrates the highlight. Foliage and clear materials have separate shading rules.

```ron
"lime": (id: 41, look: Planar(albedo: (0.61, 0.50, 0.37), vary: 0.02, drift: 0.1),
         finish: (roughness: 0.86, f0: 0.035)),
```

In a generator use `Material::planar(albedo, vary, drift).finished(0.86, 0.035)`. Supply the plane normal with the voxel block. The renderer uses the horizontal occupancy at the hit height to distinguish a wall from the sides of openings. An inclined plane such as a roof can carry light across the top steps. Use `Hard` for crisp, square elements and `Solid` for worn surfaces with a continuous normal. Use real relief for projecting mouldings and recessed apertures. They cast shadows, affect reflected light and occlude the view as the camera moves.

The directional term uses a GGX lobe with bounded peak and minimum width. The sky and local lights provide a broader sheen. Close samples of similar depth and orientation share irradiance. This preserves the change of plane at a reveal without blurring its material or geometry. The lighting cache stratifies the first 24 directions on cut surfaces. On a finished receiver each sky direction can also pick up diffuse light from the first solid it meets in the near tree within 16 metres. The second sun visibility test has limited range. The sky contribution at the second surface is estimated and the combined bounce is bounded. This approximates one bounce in nearby static geometry. It cannot propagate light down a chain of rooms.

Inside four metres the first surface can also return colour from a point light. Occlusion and attenuation are evaluated there. The influence falls off smoothly with separation from the receiving surface. The direct lamp term updates in one sampling visit. Moving a lamp marks the surrounding four metres for a new cycle of indirect samples, leaving converged sunlight and sky exposure intact.

Indirect light uses the same cache as emissive surfaces. Scenes with both indirect materials and point lights use an additional 64 MiB to retain the slowly learned term across changes of lamp position. Changing the sun in small steps updates the bounce along with direct visibility. A large jump restarts accumulation. Judge interiors after several sampling cycles and during motion.

## Thin glass

A `Clear` material with `Solid` matter can form a window. Give the block a horizontal outward normal. The renderer treats the two faces of an upright pane as parallel. It preserves the transmitted ray direction, uses the travelled thickness for absorption and traces the reflected image of the surrounding scene. It neglects lateral displacement, internal multiple images and extra interfaces in stacks of glazing. Liquids keep their existing refraction and wave response.

## Local haze

The optional `mist` field of `Air` describes a single ellipsoid fixed in world metres. For example, a low layer over a basin can use the following field.

```ron
mist: Some((center_m: (460., 84., 115.), radii_m: (260., 38., 182.), extinction: 0.0012)),
```

Extinction is per metre at the centre. Density at normalised radius *r* falls as (1 − r²)² to zero at the boundary. The shader integrates only the portion of each camera or reflected segment inside the bank. Moving the eye beyond the bank leaves haze visible when looking back through it. This is a single-scattering view effect with an ambient source. Use the gas grids for simulated plumes.

Run the optical fixtures on a Vulkan device with

```sh
nix develop -c cargo test -p voxel-scene --test emissive --test local_lights -- --ignored --nocapture --test-threads=1
```
