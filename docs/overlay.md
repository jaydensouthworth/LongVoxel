# HUD and world debug drawing

Press **F3** in Play or Edit to see the frame-rate 1% low and the cutoff spheres of scene lights. The frame rate uses the latest reporting interval of at least two seconds and 100 frames. While the viewer collects frame timings, it shows the camera’s world Y position. The headless image command also shows camera Y. Open the night mine with `voxel --view --scene night-mine --hud`, or render an image with `voxel --scene night-mine --hud --frames 80 --out mine-hud.png`.

Games use `voxel_engine::overlay` to submit their own text and shapes. Coordinates start at the top left of the rendered viewport and use physical pixels. Multiply logical lengths and font sizes by the display scale for a high-DPI window. Colours are RGBA bytes with straight alpha. Each primitive draws over those submitted before it. World lines and wire boxes are debug drawings visible through scene geometry. They clip to the camera frustum in double precision.

```rust
use glam::{DVec3, Vec2};
use voxel_engine::overlay::{Overlay, OverlayFont, OverlayView};

// Keep the list and font between frames to reuse storage and glyph coverage.
let mut hud = Overlay::default();
let mut font = OverlayFont::default();

hud.clear();
hud.rect(Vec2::new(12., 12.), Vec2::new(160., 36.), [20, 28, 35, 220]);
font.text(&mut hud, Vec2::new(20., 18.), 18, "Checkpoint 3", [240, 244, 248, 255]);
let view = OverlayView::new(&camera, [width, height]);
hud.world_box(&view, checkpoint, checkpoint + DVec3::ONE, 2., [255, 204, 92, 255]);
renderer.set_overlay(&mut gpu, &hud)?;
renderer.render(&gpu, &setup)?;
```

`HeadlessRenderer::set_overlay` retains the submitted drawing for subsequent frames. To remove it, call `hud.clear()` and submit the empty list. HUD pixels are composited after scene effects, outside temporal history. `PassTimes::hud` gives GPU milliseconds spent on the HUD within `effects`.

A window host can use `OverlayRenderer` directly. Give it a slot per frame in flight, call `prepare` after the slot’s fence has signalled, transition the display image to a colour attachment and call `record` with the content viewport. This path respects letterboxing. Call `set_format` after draining the old surface when the window format changes, and `destroy` after the final frame completes. A nonempty list draws in one instanced batch. The built-in Atkinson Hyperlegible Next font includes its OFL license. `OverlayFont::new` accepts an application-provided font.

## Cost at 1440p

On an RTX 2080 SUPER, the stationary night mine with its eight authored lights took 1.13 ms GPU p99 in each of two runs with the HUD hidden. With the HUD visible, the same scene took 1.29 and 1.27 ms. The HUD pass itself took 0.149 and 0.147 ms p99, including the headless output copy. The camera stayed fixed and both runs used quarter-rate terrain tracing.

To repeat, build the release viewer and run the following with the HUD off, on, on, then off. Add `--hud` for the two middle runs.

```sh
target/release/voxel --scene night-mine --width 2560 --height 1440 \
    --quarter --no-stream --full-start --frames 480 --out /tmp/mine.png
```

The CPU test builds the frame-rate text and overlapping light guides with warmed glyphs. With eight lamps in view, it took 0.020–0.022 ms p99. At 128 lamps this rose to 0.278–0.401 ms p99. Run `cargo test -p voxel-app measure_light_range_hud -- --ignored --nocapture` with the workspace test profile. The window test also checked that glyphs and world guides remained visible when resizing from a 640×400 UNORM swapchain to a 786×510 sRGB swapchain.
