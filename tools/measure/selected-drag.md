# Selected arch drag at 2560×1440

The full-rate editor delivered a pooled wall-clock p99 of **3.502 ms (286 FPS)** with the imported arch selected and stationary, and **4.631 ms (216 FPS)** during continuous Y-handle drags. Five of six drag intervals met the 4 ms budget. One missed it at 7.616 ms. This is a compact scene in a private fullscreen swapchain on the RTX 2080 SUPER. It measures the ordinary transform preview while the mouse is held. The scene commits its new transform on release.

| Run order | Stationary wall / GPU p99, ms | Drag wall / GPU p99, ms |
|---|---|---|
| Stationary, drag, drag, stationary | 3.389 / 2.978 and 3.466 / 2.992 | 3.870 / 3.022 and 3.312 / 3.016 |
| Drag, stationary, stationary, drag | 3.420 / 2.995 and 3.298 / 2.979 | 3.443 / 3.009 and 7.616 / 7.284 |
| Stationary, drag, stationary, drag | 3.285 / 2.981 and 3.893 / 2.994 | 3.340 / 3.015 and 3.208 / 3.010 |
| Pooled | 3.502 / 2.989 (6,820 frames) | 4.631 / 3.634 (6,687 frames) |

GPU times include setup, render passes and output copy. In the slow drag interval, 63 frames spent a median 5.091 ms in the primary trace, compared with 0.753 ms in the fast frames of that same interval. Five more primary traces exceeded 4 ms after the edited transform had been saved and the button was up. These captures do not establish the cause of the intermittent trace stalls. The lowest 1% frame rate across the six drag intervals was **131 FPS**.

## Reproduce the comparison

Use release `64b80f3` (29/29 embedded shaders matched) and a scratch project. Copy the shipped `assets/scenes/yard-import/models/arch.vox`. Import it with recipe `(format:1,source:"arch.vox",palette:{1:"stone",2:"stone"})`, keeping the default pivot. The resulting LVM SHA-256 is `1c850c60d4700dcb4f92ad7580dfc3e66cbfce0384f6e3d58165c727404b2ba9`. The fixture scene is:

```ron
(format:1,name:"selected arch",role:Scene,
 defs:{
  "world":{"main":(voxel_m:0.0625,depth:5,block:16)},
  "material":{"stone":(id:2,look:Hard(albedo:(0.82,0.54,0.22))),"grass":(id:1,look:Hard(albedo:(0.10,0.32,0.12)))},
  "model":{"arch":(from:File("arch.lvm"))},
  "layer":{"floor":(is:Generator(kind:"core:flat",with:(top_m:0.25,surface:"grass"))),"props":(is:Placed(by:List))}},
 entities:[
  (id:"start",parts:{"Spawn":(),"View":(fov_deg:60),"Transform":(at:(6.0,1.15,8.0),rot:Yaw(0.0))}),
  (id:"arch",name:"Imported arch",parts:{"Placed":(model:"arch",layer:"props"),"Transform":(at:(10.0,0.25,8.0))})])
```

Use headless Gamescope with XWayland input and `--prefer-vk-device 1002:13c0 --backend headless --expose-wayland -w 2560 -h 1440 -W 2560 -H 1440 -r 500`. The AMD integrated GPU composed the private output and the engine selected the RTX for rendering. Give Gamescope a private runtime directory and unset its inherited display variables. In its child, unset the Wayland display and socket so the viewer uses the compositor's private X display. Run:

```sh
LV_PRESENT=mailbox LV_SWAP_IMAGES=3 LV_DUMP_LATENCY=latency.csv LV_DUMP_TIMES=gpu.csv \
  "$voxel" --scene "$scene" --edit --fullscreen --width 2560 --height 1440 \
  --no-cb --no-effects --no-sim --full-start --exit-after 47
```

All three launches reported `Full`, fullscreen, and an actual `2560x1440 B8G8R8A8_UNORM FIFO x3` swapchain. The private display rate and presentation policy affect wall-clock results.

Select `arch` using **H**, **Ctrl+F**, type `arch`, then **Enter**. The green Y grip was at (1280, 506). In both conditions, send 469 XTest absolute pointer positions at 120 Hz over 3.9 s. For input index `i = 0…468`, keep X fixed and set Y to `506 + round(-72*t + 56*sin(4*pi*t))` with `t = i/468`. Hold the left button only in the drag condition. Capture the preview after the final input, release, save, undo and save again before the next interval. Both captures in the reverse-order run showed the grip at (1280, 434) before release. All six saves placed the arch at (10, 0.4809401154467636, 8) and every undo restored (10, 0.25, 8).

Record wall-clock epoch times at the first and last input. Discard 0.20 s at each end, excluding screenshots, release, save and undo. For each remaining draw `k`, pair the interval ending at draw `k+1` with the GPU query row whose `gpu_frame` equals `k`. Require both frame boundaries to fall inside the interval. The table uses sorted index `floor(0.99 × n)` with no outlier removal.
