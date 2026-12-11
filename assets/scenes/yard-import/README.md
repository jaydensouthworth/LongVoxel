# Importing a MagicaVoxel model

The yard variant places a stone and oak arch. Its original MagicaVoxel model, import recipe and generated LVM are in `models/`. From the project root, rebuild the LVM and open the yard with these commands.

```sh
cargo run --release -p voxel-app -- --scene yard-import --import-vox assets/scenes/yard-import/models/arch.import.ron
cargo run --release -p voxel-app -- --scene yard-import --view
```

An import recipe named `arch.import.ron` writes `arch.lvm` beside it. The source path is relative to the recipe. Map each occupied palette index from the source grid to a material name in the receiving scene. A source index of 1 is the first MagicaVoxel palette colour. The generated model stores the material names so another scene can assign its own material bytes.

Each MagicaVoxel cell becomes one engine voxel. The source uses Z up, and the engine uses Y up. Source cell `(x, y, z)` becomes engine cell `(x, z, size_y - 1 - y)`. The default pivot is at the centre of the base. To choose another, specify source-grid **edge** coordinates with `pivot: Some((x, y, z))`. This arch uses `(0, 12, 0)` so the entity transform is the low corner of its engine grid.

For files containing multiple grids, give the zero-based index in file order, for example `model: Some(1)` for the second grid. Import extracts that local grid from VOX versions 150 and 200. Place and orient it with the scene entity's Transform. MagicaVoxel scene-node transforms, animation and material rendering settings are outside the local grid.
