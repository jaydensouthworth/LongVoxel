# Renderer startup and viewport changes

The engine shares one Vulkan pipeline cache across a device's terrain,
actor, particle, gas and overlay renderers. Terrain pipelines compile in
parallel at startup. A window resize keeps the large ray allocation tied
to the exact number of tiles. Only the three arrays of 32-bit metadata
get extra space. This lets viewports from 1 to 3,839 tiles use a single
specialization. Above that, the capacity rounds up to the next power of
two. A tile covers 32×32 pixels. The 3,839 threshold lets the host and
shader agree about the 65,535 workgroup limit, including recovery rays.

## Measurements

These timings cover terrain renderer creation on the RTX 2080 SUPER,
with six Rayon workers. The Vulkan device already exists. Width changes
from 832 to 1025 and height stays at 513. Each column includes creation
of the new render targets. Times are milliseconds for a single sequence.

| Build and cache | First | Same size again | New width |
| --- | ---: | ---: | ---: |
| Serial build, cold | 2226.39 | 9.40 | 2228.94 |
| Parallel build, cold | 438.95 | 6.70 | 404.84 |
| Parallel build, driver disk cache disabled, cold | 533.52 | 5.58 | 419.21 |
| Same, shared tile capacity, cold | 500.37 | 5.47 | 7.65 |
| Shared capacity, next process, driver disk cache disabled | 15.32 | 5.49 | 7.45 |

The last two rows use a fresh engine cache and its first restart. With
both disk caches disabled, a second device still spent 418.76 ms at the
original width. These measurements exclude starting the app, compiling
other renderers, building worlds, presenting frames and waiting for a
resized swapchain. See the [flight measurements](native-full-rate.md)
for wall frame times. A full renderer recreation still exceeds 4 ms.

To reproduce the last pair, run from the development shell with an
empty temporary directory. The driver variable below applies to NVIDIA.

```sh
export LV_PIPELINE_CACHE="$(mktemp -d)"
export RAYON_NUM_THREADS=6 __GL_SHADER_DISK_CACHE=0
for run in 1 2
do
    cargo test -p voxel-engine --test pipeline_start -- --ignored --nocapture
done
cargo test -p voxel-engine --test wide_rays -- --ignored --test-threads=1
```

## First mesh in a voxel scene

`BodyRenderer::prepare_meshes` starts the eleven independent color,
shadow, refit and reflection pipelines on up to three low-priority
threads. In the editor, importing the first GLB starts the work. An
immediate drop displays its transform handles, bounds and inspector.
Framing, moving, deleting, undoing and saving the entity are available
during compilation. The editor uploads the current geometry when the
pipelines are ready, including changes to actors made during the build.
Play requires the actor preview to be ready. An engine that loads the
geometry synchronously can keep calling `set_meshes` directly.

On a 2080 SUPER, dropping the courier GLB into Yard used to stall the
editor for 7,165 ms cold or 128 ms with an engine cache. The new cold
build took 4,666 ms in the background. A UI replay placed, undid,
restored and framed the actor. The largest logged frame was 57.6 ms
cold and 55.2 ms warm. The warm compilation took 79 ms and finished
before placement. Those numbers use the optimized development binary
in a private 1,760 × 1,050 desktop session with validation off. They
measure the editor's response to an import. Use the native fullscreen
flights for gameplay frame times.

Pipeline handles are cached by layout and attachment formats for the
renderer lifetime. Removing all actors frees their geometry. Bringing
one back reuses the programs. Releasing the renderer joins any pending
task before destroying its layout. The device joins remaining jobs
before serializing the cache and destroying the device.

## Disk cache

The default directory is `longvoxel/pipelines` beneath the user's
cache directory on Linux and macOS or local application data on Windows.
Set `LV_PIPELINE_CACHE` to a private directory to isolate runs, or to
`off` to disable persistence. Projects and packages never supply cache
bytes. Only use trusted directories. The checksum detects accidental
corruption.

The loader checks the Vulkan header, device and vendor IDs, pipeline cache
UUID, driver version, process word size, length and CRC32. A rejected file
starts an empty cache. Data above 64 MiB is skipped. If loading old
data and adding new shaders would exceed that cap, the cache retires
the loaded generation with an empty marker. The next run can persist
the current set without retaining years of shader changes. The device writes
changed data via a temporary file at shutdown. A read-only cache or a
driver without cache support still permits rendering.
