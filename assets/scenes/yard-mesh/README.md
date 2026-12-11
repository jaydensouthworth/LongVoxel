# Import a Wavefront mesh into the yard

The buttress has a concave stone profile and sloped timber coping. The scene places its converted model at a quarter turn using an ordinary `Placed` component. Rebuild the model and open the scene from the repository root.

```sh
cargo run --release -p voxel-app -- --scene yard-mesh --import-model assets/scenes/yard-mesh/models/buttress.import.ron
cargo run --release -p voxel-app -- --scene yard-mesh --view
```

The importer writes a named-palette `.lvm` beside the recipe. The source OBJ uses local Y-up coordinates. Set `voxel_size` in source units per output voxel. This buttress uses metres and a 6.25 cm voxel, so it keeps its dimensions in the yard. The OBJ bounds start the output grid. An explicit pivot is a point in the original OBJ coordinates. Omitting it puts the pivot at the centre of the grid's base.

Map each used `usemtl` name to a material defined by the receiving scene. For faces preceding the first `usemtl`, map the empty string. A referenced MTL library supplies its `newmtl` names. Colour, texture maps and lighting come from the scene material. The reader accepts positive or relative vertex indices, including indices with texture or normal suffixes. It triangulates simple planar polygons, including concave faces. Export curved surfaces as polygons first.

With `fill: Surface` (the default), every voxel whose closed box touches a triangle gets the face material. Surface mode supports open meshes. Where several faces touch one voxel, the later face supplies its material. `fill: Solid("stone")` requires two incident faces per geometric edge. It keeps the surface materials and fills all empty cells cut off from the exterior in the six face directions, including enclosed cavities. Use Surface to retain hollow interiors. The recipe, source, material library and compiled model are included here.
