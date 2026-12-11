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
