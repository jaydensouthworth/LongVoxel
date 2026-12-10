<!-- The position audit made for step 4b's part B (2026-12-10), by a read-only agent: every place a shader or
     the renderer takes something from a position, sorted by what a shift of a tree's window does to it. As it was
     returned; nothing in it has been checked by running anything. -->

# Position audit for step 4b part B

Read only: nothing was built, run or edited. Every shader in `crates/voxel-engine/shaders/` (39 files) was read whole, plus the Rust files named. Four files outside your list also had to be read because they fill the uniform block or hand positions over: `voxel-engine/src/atmosphere.rs`, `voxel-engine/src/headless.rs`, `voxel-app/src/live.rs` (where `Live::frame` is) and `voxel-scene/src/scene.rs` (where `WorldInfo` is made).

All paths below are under `/home/jayden/Documents/LongVoxel/crates/`.

Shorthand:
- **tv**: tree (window) voxels. **m**: metres from the tree's corner. **fu**: far-tree units (16 m) in the far tree's own coordinates. **eye-rel**: already relative to the camera.
- Shader values are f32 unless said.
- **A (window's own)**: a tree walk or box test that has to be in the window's coordinates, and is right after a shift exactly when `pc.pos` is re-expressed.
- **Cn / Cf**: the near / far corner.

## Findings that differ from the design's list

1. **Altitude.** `atmo.glsl:51,71` takes `pc.pos.y` as altitude above the world's datum, and `renderer.rs:1168` does the same on the CPU. A y shift changes the sky, the haze, the sun's colour and all three ambient terms. Following in y moves the window eight cells down at the spawn, so this hits on the first shift.
2. **Tops.** `tops.x` and `tops.y` are worked out once from the built trees (`voxel-scene/src/scene.rs:497,544`) and set only by `bind_world`. They need re-expressing on a y shift, and they are also wrong once a slab with higher ground enters: rays are cut to sky at `tTop`.
3. **Far root size.** It is derived in three shaders as `misc.y / farScale + 2 * misc3.y`, which holds only while the near window sits in the middle of the far one in x and z.
4. **Landings.** The rain's landing heights are kept on the GPU as window y (`landing.comp:41`), a few thousand rewritten a frame. This is kind C and is not on the design's list.
5. **Wind.** It needs three phase offsets, each reduced mod one turn by itself: gust, swell and tremble use different combinations of along and across.
6. **Light cache.** The table stores 32-bit fingerprints, so it cannot be moved; keys have to be made absolute. Parent lookups (`s * 2^k`) pass 65,536 voxels for the coarsest texels and need doing as `qAbs >> k`.
7. **Nothing in window coordinates** is held by the gas grids, the sheet tile map and its heights, the body lists, or the particle pool. They are in the simulation's coordinates or relative to the eye or their own origin. What matters for them is which eye they are given (see precision, point 6).
8. **Binade boundary.** The window's middle is 2^15 m = 2^19 voxels, an f32 binade boundary on every axis (see precision).

## Shaders

### `voxel-engine/shaders/frame.glsl`
- L3-44, the uniform block: see summary 1.
- L50-61 `throughChange(ro, dir, tMost)`: `hotLo/hotHi - ro`, tv. A (difference), given the hot boxes are moved (C, `renderer.rs:247`).
- L63-68 `cameraRay`, L174 `pixelRay`: directions. A.
- L93-281 trace pattern, jitter, `tracedAgo/Last`, `gbufCell`, `isTraced`, `tracedStamp`: screen coordinates and frame index. A.
- L237-245 `mirrorCode/mirrorDepth`, L364 `nearDepth`: distances. A.

### `voxel-engine/shaders/svo.glsl`
- L94-112 `Hit.cellPos`: tv (or fu) as float holding whole numbers, exact. It is the source of every grain hash and cache key below.
- L169-185 `leanAt(pv)`: `pv` is tv x,z. Three waves: swell `across*0.37 + along*0.21`, gust `along`, tremble `along + across*0.7`, all in turns with `k = wind2.y / 2pi` a voxel. **B.**
  - Add three offsets from the CPU in f64, each reduced mod 1 turn by itself: `k*a`, `k*(0.37*b + 0.21*a)`, `k*(a + 0.7*b)`, where `a = dot(wind, Cn.xz)` and `b = dot(perp, Cn.xz)` in voxels.
  - Reducing `a` and `b` first and scaling after is wrong.
- L295-451 `traceLean`:
  - L319 `LEAN_AT` calls `leanAt(ro.xz + rd.xz*t)`: B through `leanAt`.
  - L325-350 the walk, L389 `cellPos`: A (window's own).
- L463-668 `traceThrough`, L689-790 `traceOcc`: A (window's own). `ro` is split into whole and fraction at L510-512 and L707-709 (see precision).
- L794-806 `valueNoise2(p)`: hash of `floor(p)` on a lattice. **B**, no period.
- L814-824 `voxelShade`:
  - L817-819 grain: hash of `ivec3(floor(cellPos / cs))` and `uint(cs)`. Integer cell. **B.** Add `cornerCells << (16 - log2 cs)` (near) or `<< (14 - log2 cs)` (far) before hashing. This is whole and exact, because a cell that carries a material is never larger than one shift cell (65,536 tv near, 16,384 fu far), and uint wrap is harmless in the hash.
  - L821-822 drift: `valueNoise2(wp/9)` and `valueNoise2(wp/47 + 31.7)`, `wp` in m. **B.** 4,096/9 and 4,096/47 are not whole. For each lattice add `corner_m / L` split on the CPU in f64 into a whole part (added to the lattice index, mod 2^32) and a fraction (added to `p` before `floor`). Near and far hits need their own tree's corner.

### `voxel-engine/shaders/svo_walk.glsl`
- L41-48 box test against `[0, S]`, L56-58 the whole/fraction split, L70 `ip`, L210 `cellPos`: A (window's own).
- L187 `tc < pc.wind2.x`: distance. A.

### `voxel-engine/shaders/trace.comp`
- L200 `ro = pc.pos.xyz / VOXEL_M`: tv. A (window's own).
- L207 `tTop = (pc.tops.x - ro.y) / dir.y`: a difference, right only if `tops.x` is re-expressed on a y shift and is still the top of what the window holds (finding 2).
- L213 `tHand`, L228/231/461 `wind2.x`: distances. A.
- L217-262 the walks: A (window's own). L245-250 `traceLean`: B through `leanAt`.
- L271 `tilePass[TILE_MET]`: frame number by screen tile. A.
- L316 `ro += (dir - bent) * hit.t`: a derived tv position. A; rounded per pixel (precision).
- L337 `farS = misc.y / farScale + 2 * misc3.y` and L338 `roF = ro / farScale + vec3(misc3.y, 0, misc3.y)`: **B / uniform.** The offset has to be a vec3, `Cn/256 - Cf` in fu, changing on either tree's shift, with y no longer 0. `farS` has to be given outright.
- L342-347 `tExit`, `tCont`: A. L348 `tTopF` from `tops.y`: as L207, for the far tree.
- L424 `hit.cellPos = floor(roHit + dir*hit.t)`: tv. It feeds nothing kept (cell size 1, no material, and `cellMid` is made again at L547). A.
- L439-448 `seenCells`: `uvec3(hit.cellPos) >> lv`, 18 bits an axis, with level and tree. Integer cells of the tree as drawn. **C**: read back two frames late (`renderer.rs:1694,1790`) and handed to the streamer. They have to be said with the corner they were drawn at, or dropped until the packet is in. The table slot at L445 is cleared every frame and is harmless.
- L456, 469-475, 634 depths stored: distances. A.
- L503-514 grain (L506-508) and drift (L510-512), in line: **B**, exactly as `voxelShade`. `wp = hp.xz * VOXEL_M * scale` is metres from the far tree's corner for far hits.
- L521-557 lighting texel: `q = ivec3(floor(cellMid / s))`, tag `lvl | face<<5 | tree<<8`, `lcFindOrInsert`. Integer cell, exact. **B and C.**
  - Add `cornerCells << (16 - lvl)` near, `<< (14 - lvl)` far.
  - Whole for every `s` there can be (`s <= 65,536` tv or 16,384 fu).
  - Absolute keys wrap at 2^32 voxels (268,000 km), which costs one flush of the cache there.
- L547 `cellMid = (floor(litAt / s) + 0.5) * s` for water: the same key, from an f32 position.
- L572-581 parent texels: `floor(cellMid / (s * 2^k))`, k = 1..3. **B and C.** `corner / (s * 8)` is not whole once `s > 8,192` tv. Take the parent as `qAbs >> k`, which equals the present expression for a whole `q`.
- L591, L603: pixel and frame. A.
- L618-625 `LightReq.posS`: tv or fu. A: the queue is served by `light.comp` in the same frame and emptied (`renderer.rs:1705-1727`).

### `voxel-engine/shaders/lightcache.glsl`
- L49-53 `lcHash(q, tag)`, L61-95 `lcFind` / `lcFindOrInsert`: the persistent table (`renderer.rs:175,368`, zeroed only at start, `renderer.rs:1460`). **C.** It keeps only a fingerprint, so entries cannot be moved on a shift. The keys have to be absolute at their call sites: `trace.comp:549-557,573-574`, `mirror.comp:209,221-222`, `sheet.comp:737,747-748`.
- L126 `lcCoarseWant` reads `tops.z` (travel): must be 0 across a shift at rest.
- L130-137 `LightReq`: per frame. A.

### `voxel-engine/shaders/light.comp`
- L32 `farS`, L95 `orgF = org / farScale + vec3(misc3.y, 0, misc3.y)`: **B / uniform**, as `trace.comp:337-338`.
- L43, 65, 82, 109-110 `org` from `posS`: tv. A (window's own).
- L67-68, 86, 92, 96, 112 `topNear` / `topFar`: differences against tops (finding 2).
- No hash from a position (`rng = r.seed`, pixel and frame).

### `voxel-engine/shaders/shade.comp`
- L52-74 `mirrorLit`: `cloudShade(at)` is a difference (A, given `cloudA` is moved). `aerialPerspective` takes altitude (**B**, see `atmo.glsl`).
- L101-102 `p = pc.pos.xyz + dir*dist` (m), `waterNormal(p, ...)`: **B** (see `water.glsl`).
- L111, L214 `skyRadiance`; L381, L400 `aerialPerspective`: altitude. **B.**
- L125, 140, 227, 242, 277-281, 389 `cloudShade` / `cloudWet` / `cloudOverFrom` on m positions: differences against `cloudA`. A, given `cloudA` is moved.
- L306-307 `at = pc.pos.xz + dir.xz * t`, then `gustAt(at)` (**B**) and `windStrength(at)` (difference against `windZone`).
- L264 cache read by slot; `gbufMirror`: no positions. A.

### `voxel-engine/shaders/atmo.glsl`
- L51 and L71 `alt = pc.pos.y`: m up, taken as altitude. **B.** Give the eye's altitude above the world's datum as its own number (window y plus the corner's y in metres; f32 is ample).
- Reached from: `shade.comp:73,111,214,381,400`; `weather.glsl:460,542`; `gas.comp:254,259`; `gas.frag:360`; `body.frag:399`.
- The rest is directions.

### `voxel-engine/shaders/wind.glsl`
- L8-15 `windStrength(p)`: `distance(p, windZone.xy)`. A (difference), given the zone centres are moved.
- L21-27 `gustAt(p, ahead)`: `sin(along*k - wind.w)`, `sin(across*k*0.37 + along*k*0.21 - wind2.w)`, `p` in m. **B.**
  - The gust and swell offsets as under `leanAt` (radians here; no tremble).
  - Folding them into `wind.w` and `wind2.w` does not work for the sway's tremble, which uses `5 * wind.w`.
- Callers: `shade.comp:307`, `psim.comp:144,219`.

### `voxel-engine/shaders/water.glsl`
- L6-18 `noiseGrad`: lattice hash. L26-38 `rippleSlope`: `q = p / LEN[i] + (37.1, 11.9)*i`, LEN = 1.7, 0.52, 0.19 m. **B**, no period.
  - A whole/fraction offset for each of the three lattices and each axis, as for the drift.
- Callers: `shade.comp:102`, `mirror.comp:129`. These reach `p` by different arithmetic today.
- Not sure it can be made bit-exact: see precision, point 4.

### `voxel-engine/shaders/weather.glsl`
- L32-64 `cloudShade`, L67-76 `cloudWet`, L486-580 `cloudAffine` (L493 `ro = origin - cloudA`): differences. A, given `cloudA` is moved.
- L524 hash of `ci`: the cloud's own cell. A.
- L221-277 `gasUvw`, `gasOut`, `gasShare`, `gasAt`: eye-rel against `gasLo`. A.
- L341-372 `gasCubeIs` / `gasCubeShade`: the lattice is the world's mod 64 m (`gasMore[0]`). The lumps are read at `q/16` and `q/64` with a repeating sampler (`gas.rs:349-351`). A: periods 16 m and 64 m, which divide 4,096 m.
- L398-414 `gasCubeOf`: `floor(q / s) * s`, s = 0.25 to 4 m, in that lattice. A: period 64 m.
- L421-462 `gasAffine`: `from = origin - pc.pos`. A. L460 and L542 `aerialPerspective`: altitude, **B**.

### `voxel-engine/shaders/mirror.glsl`
- None. What a pixel keeps is albedo, normal, light and a distance code; `mirrorFar` is metres from the surface. A.

### `voxel-engine/shaders/mirror.comp`
- L126-129 `ro`, `pw = ro + dir*tS`, `waterNormal(pw * VOXEL_M, ...)`: **B** (ripples).
- L145 `roR`, L151 and L167 `traceClear`: A (window's own). L149 and L166 tops. L160-161 `farS` / `roF`: **B / uniform**.
- L197 `voxelShade(h.matId, h.cellPos, cs, hp.xz * VOXEL_M * scale)`: **B** twice (grain, drift).
- L206-209 texel key, L221-222 parents: **B and C**, as `trace.comp`.
- L237 pixel and frame. L246 `LightReq`: same frame. L258 distance. A.

### `voxel-engine/shaders/mirrorlist.comp`
- L131 `v0 = camDelta() + dir*tS`, L134 `toPrev`, L184 level against `prevRay().y * tp`, L201 `tops.z`: eye-rel differences. A.
- L166-168 reads of `gbufMirror`, `mirrorFar`, `tPrev`: distances. A.

### `voxel-engine/shaders/resolve.comp`
- L111 pixel hash; L125-162, L278-295 reprojection: eye-rel. A.
- L313-324 `leanWhen(pv, gone, t)`: the same three waves as `leanAt`, with `sin`; `pv` is tv at L334. **B**, the same three offsets.
- L359 `ro`; L408 `throughChange(ro, dir, ...)`: A, given the hot boxes are moved.
- L601-607 previous directions, `tPrev - tops.z`; L663 hole pixels; L693-724 near depths: A.

### `voxel-engine/shaders/reproject.glsl`
- L18-20 `camDelta = (pos - prevPos) / VOXEL_M`: A (difference), and exact only while both are in one window. `prevPos` is C.
- L24-45: eye-rel. A.

### `voxel-engine/shaders/raystart.glsl`
- L85 hash of a screen tile. A.
- L89-95 previous directions; L136-150 `tops.w`, `tops.z`, `tNearPrev`; L188-241 pyramid: distances. A.
- L154 `dv = (pos - prevPos) / VOXEL_M`: A (difference); C through `prevPos`.

### `voxel-engine/shaders/beam.comp`
- L25-28 `ro`, `traceSVO`: A (window's own). `beamT`: distances.

### `voxel-engine/shaders/landing.comp`
- L29 `particleAt`: the lattice of boxes is the CPU's (`particles.rs`). L32-37 `from`, `ro = (pc.pos + from) / VOXEL_M`: A (window's own).
- L41-44 `y = pc.pos.y + from.y + dir.y * hit.t * VOXEL_M` stored in `landings[]`: m up in the window, f32. **C.** It persists on the GPU and is read at `particle.vert:237` as `land = y - pc.pos.y`.
  - Either the shift is added to all of it, or it is kept as a height with no window in it: `from.y + dir.y*t*VOXEL_M - d.zone.y`, read back as `+ d.zone.y`, both terms eye-rel.
  - The `line` beside it (L44, `particle_common.glsl:58-60`) is the box's index mod 4,096 from `particles.rs:302-305`. See that entry.

### `voxel-engine/shaders/particle_common.glsl`
- L5-18 `boxOrigin`, `travel`, `cell`: fractions and whole parts of `centre / size` worked out on the CPU. B if the CPU is fed window coordinates (see `particles.rs`).
- L43-62 `particleAt`: pure arithmetic on those.
- L69-74 `Particle.posAge`: m from the particles' own origin. The pool is **C** only through that origin (`SimFrame.origin`, L102).

### `voxel-engine/shaders/particle.vert`
- L46, L141 `cloudShade(pc.pos + P)`; L204 zone; L213-223 `eye = pc.pos - cloudA`: differences. A.
- L131 `P = posAge - camTime`: A.
- L156-158 swash: `w = origin.xz + posAge.xz` (m), `sin(w.x*0.23 + w.y*0.31)`, `sin(w.x*0.9 - w.y*0.7)`. **B.** Two phase offsets, each reduced mod 2pi in f64: `0.23*Cx + 0.31*Cz` and `0.9*Cx - 0.7*Cz`.
- L173-175 snap to the voxel grid from the origin (a whole number of voxels): A, period 1 voxel.
- L231-237 landings: **C** (see `landing.comp`).

### `voxel-engine/shaders/particle.frag`
- L35 depth; L53-54 hash of a cell within the square and the particle's own number. A.

### `voxel-engine/shaders/psim.comp`
- L142, L190 `world = origin.xyz + at`: m.
  - Used for tree walks (L151-167, 199-208, 240, `sunAt` L59-64, `waterDepth` L70-78): A (window's own). So `SimFrame.origin` has to be given relative to the window.
  - Used for `gustAt(world.xz)` at L144 and L219 (**B**) and `windStrength` at L219 (difference).
- L62 `tops.x`.
- L181 `at = posAge + shiftDt`: the particles' own re-basing; nothing for a window shift.
- L231-232 wander: `sin(at.z*0.9 + ...)`, `sin(at.x*0.7 + ...)`, `sin(at.y*1.1 + at.x*0.6 + ...)`, with `at` from the particles' origin. Not window-dependent. Its phase already jumps whenever that origin moves 256 m. Said for completeness, not a shift fault.
- L238 `distance(at, camTime)`: A.

### `voxel-engine/shaders/gas.comp`
- L96-229: everything eye-rel (`rd*t`, `gasLo`) or in the 64 m lattice (`anchor`, L187-197). A.
- L254, L259 `aerialPerspective`: altitude. **B.**

### `voxel-engine/shaders/gas.frag`
- L218-222 `tNear`, `tOut`: distances. A.
- L219-220 `pc.pos.xyz == pc.prevPos.xyz`: A only if both are made from one corner (C, `prev_cam`).
- L308-336 anchor and cubes: lattice. A.
- L348-349 hash of `mod(c0, 64) / s`: A, period 64 m.
- L360 `aerialPerspective`: altitude. **B.**

### `voxel-engine/shaders/body_common.glsl`, `body.vert`, `bodylight.comp`, `body.frag`
- `BodyInst.pos`: eye-rel. A.
- `body.vert:69` `(pc.pos + b.pos) / VOXEL_M`; `bodylight.comp:33,47,65`; `body.frag:341`: A (window's own).
- `bodylight.comp:48,66` `tops.x`.
- `body.frag:250-252` `cell = floor(eye + rd*scene - rd*0.02) + 0.5`: tv. A, period 1 voxel.
- `body.frag:356-357` grain of the body's own cell and model: A.
- `body.frag:399` `aerialPerspective`: altitude. **B.**
- `bodyLight[]` is kept by slot, not by place.

### `voxel-engine/shaders/sheet.glsl`
- L62-91 `sheetTile` / `sheetCell`: tiles from the map's corner; heights `word.g + q * UNIT` in m up, in whatever datum the tiles came in (the simulation's y, f32).
- L150-203 `sheetAt`: `m = xz - sheetMap.xy` is eye-rel. L156 snap to the voxel column and L194 snap of the surface to a voxel: A, period 1 voxel.

### `voxel-engine/shaders/sheet.comp`
- L135, 152, 337, 349: eye-rel against `sheetMap.xy`. A.
- L297 `eyeY = pc.sheetMap.z`; L201-243, 319, 343-347, 380-478, 589: heights compared in the tiles' datum. A as long as `sheetMap.z` is the eye's height in that same datum (see `sheet.rs`).
- L729-737 `litAt = ro + dir*tw`, key `ivec3(floor(cellMid / s))`, tag `lvl | 6<<5`; L747-748 parents: **B and C**, as `trace.comp`.
- L759, L765 pixel and frame. L774 `LightReq`: same frame. A.

### None
`schedule.comp`, `holes.comp`, `hold.comp` (L27 is eye-rel), `depthpyr.glsl`, `depthpyr.comp`, `gas.vert`, `gaslayer.glsl`, `body_depth.glsl`: screen coordinates, distances and frame numbers only.

No push constant anywhere carries a position (list bases, modes, counts, and the target's size and corner in pixels).

## Engine

### `voxel-engine/src/renderer.rs`
- L77-87 `WorldInfo`: `far[1]` is one offset for x and z in fu, as f32; `near_top_vox`; `far_top`. Set once, L869-877 `bind_world`. **C** (findings 2 and 3).
- L224 `prev_cam: Option<[[f32;4];4]>`, written L1773, read L1167 and L1342: m, f32. **C.** Both it and the camera have to be made from the same corner on the shift's frame.
  - Otherwise `prev == cam` (L1223-1225) and `moved` (L1342) fail, `tops.z` (L1232) jumps by 65,536, and every reprojection is off by a cell.
  - `Vec3 - shift` is not exact in general: make it again from f64.
- L247 `hot: Vec<([f32;3],[f32;3],u32)>`, written at L1084-1098 `note_changed_box(lo: [i64;3], hi)` by `v as f32`, read L1290-1291: tv, f32 holding whole numbers. **C.**
  - Subtract the corner before `as f32`, and subtract the shift from the boxes held (exact). Or keep them as i64 of the world and convert each frame.
  - The caller passes the same i64 it gives `Streamer::rebuild`, which per part A are the world's (`live.rs:484-488`).
- L191 `clouds`, set at L974 from `effects.cloud_params()` (`effects.rs:496`, `base as f32`), read L1264: m of the world, f32. **C.** Keep the f64 and give `base - corner` each frame.
- L201 `wind_zones`, set L995-998 (`center as f32`), read L1250-1257 (the wind's strength at the eye, a difference) and L1289: **C**, the same.
- L1162 `pos`: m, f32, from `Camera.pos`.
- L1168 `sky_terms(&env, camera.pos.y)`: altitude. **B** (finding 1).
- L1202 `misc3: world.far`. L1229-1236 tops, travel, clearance.
- L1267-1288 wind: phases from time alone. The corner's phase offsets are to be added here.
- L1292-1301 gases and sheets: passed through from `gas.rs` and `sheet.rs`.
- L175 `lc_buf`: **C** (keys).
- L215-216 `seen_buf` / `seen_read[2]`, L1694-1695 copy and clear, L1790-1800 `take_seen` ("those of the frame before last"): **C.** The corner each parity's copy was drawn at has to go with it.
- L145-162 `color`, `t_img`, `t_near`, `t_hold`, `stamp`, `gbuf_mirror`, `mirror_far`, the pyramid, ray list, holes and tile lists: colours, distances along a ray, pixel coordinates and frame numbers. A; nothing to move.
- L1705-1727: the request queue is served and emptied within the frame. Its positions never cross a frame today; the comment at L1486-1487 is from when they did.
- Rest state (`rest_frames` L235 and L1767, `world_dirty` L244) holds no position, but note: applying a shift's packet calls `note_world_changed` (`voxel-app/src/viewer.rs:1122-1124`), so the frame of a shift is never "at rest" to the renderer (`light2.y/z = 0`, `rest_frames = 0`), as for any packet.

### `voxel-engine/src/types.rs`
- L9-84 `FrameParams`: summary 1.
- L137-142 `Camera.pos: Vec3`: m, f32.
- L158-195 `FrameSetup.clearance_vox`: a distance.

### `voxel-engine/src/gpu_world.rs`
- None positional (byte offsets).
- L65-123 `record_packets` is where a packet is applied. `Packet::corners` (`stream.rs:109`) is not read anywhere yet. The renderer's corner has to change in the frame this is recorded for.

### `voxel-engine/src/gas.rs`
- L175 `GasPuff.origin_m: [f64;3]`, the simulation's (`voxel-app/src/scene_sim.rs:261`). L572 `low = origin_m - view.eye` in f64, then f32: A (difference). Nothing on the GPU is in window coordinates.
- L214-225 `GasView::of(camera)`: `Camera.pos` f32 to f64. It has to be the eye in the puffs' coordinates (the world's).
- L592 `eye.rem_euclid(64.0)`, L584 drift mod 64: A, period 64 m.

### `voxel-engine/src/sheet.rs`
- L87-115 `SheetTile`: `key: [i64;2]` in the simulation's tiles of 64 m; `span`, `top`, `level` in f32 m up, the simulation's y.
- L214-236 `prepare(eye: [f64;3], ...)`: `eye_tile`, `map_lo`, `in_map`.
- L331-333 `map_lo * tile_m - eye` in f64, then f32: A (difference).
- L334 `eye[1] as f32` becomes `sheetMap.z`.
- L286, L298: heights written into the map image.
- Nothing here is in window coordinates, so nothing is to be moved, provided `eye` is the world's. A window-relative eye would be off by the corner's y against the tiles' heights (**B**).
- Not sure what part B intends, since the design lists the tile map as to be moved. It is settled by whether `voxel-sim` goes on giving heights as the world's y in f32 (see precision, point 7).

### `voxel-engine/src/bodies.rs`
- L48-50 `BodyInstance.pos`: eye-rel, f32. A.
- L97 `lit: Vec<(u64, u64)>`, L104-114 `where_key(cam, b)` = hash of `round((cam + pos) * 1000)` as i64 mm, used at L439-461: **C.**
  - Given a window-relative `cam`, every body's key changes on a shift and all are queued for relighting at once.
  - That is a cost on the shift's frames, not a pop: they keep their light meanwhile.
  - Give it the world's eye (f64).

### `voxel-engine/src/particles.rs`
- L201-319 `particle_draws(.., cam_pos: [f64;3], ..)`:
  - L230-241 the box about the eye, from zones in f64 m of the world.
  - L269-272 `frac(centre / size)`, L282-285 `frac(lean * centre[1] / size)`, L302-305 `floor(centre / size) & 0xFFF`: a lattice of boxes of arbitrary size in the coordinates of `cam_pos`. **B** if that is window-relative; unaffected if it is the world's eye in f64, which the signature already takes. Each landing's `line` goes by this lattice, so a wrong one makes all the rain vanish until found again.
  - L276-280, L289-293: differences. A.
- L164 `sim.origin: Option<[f64;3]>`, L642-645 `want = round(cam_pos / 256) * 256`: in the coordinates of `cam_pos`. 256 m divides 4,096 m.
- L822 `want as f32` is the shader's `SimFrame.origin`, which the tree walks use. It has to be `want - corner_m` (a multiple of 256 m inside the window, exact in f32). The pool is then not touched by a window shift, and `shiftDt` (L644, L820) is unchanged.
- L590 `burst(pos: [f64;3])`, L715 `rel = pos - want`, L725-726, L818: f64 differences. A.

### `voxel-engine/src/effects.rs`
- L71-75 `ParticleZone`, L85 `Cloud.base`, L343 `Emitter.pos`, L382 `WindZone.center`: f64 m of the world.
- L367-373 `Emitter::place(cam)`: f64.
- L496 `cloud_params`: `base as f32` (see `renderer.rs` L974).

### `voxel-engine/src/atmosphere.rs` (not on your list)
- L96-97 `sky_terms(env, alt)`: `sun_color`, `amb_up`, `amb_side`, `amb_down` from the altitude. **B** with `renderer.rs:1168`.

### `voxel-engine/src/headless.rs` (not on your list)
- L213-223, 234-245, 289-300: the same hand-offs as the viewer (`particles.prepare`, `bodies.upload`, `GasView::of`, `sheet.prepare`), each from `setup.camera.pos as f64`.
- L274 `note_changed_box`.

## App and scene

### `voxel-app/src/viewer.rs`
- L715, L875-884: the camera is integrated in f32 m.
- L923-938 `submerged` / `clearance_vox(cam.pos / VOXEL_SIZE_M as f64)`: voxels of the world, which the streamer turns inside.
- L982-991 `particles.prepare(.., [cam.pos as f64], ..)`.
- L1006 `live.frame(&self.cam, ...)`.
- L1036-1041 `bodies.upload(.., eye as f64, ..)`; L1042 `GasView::of(&self.cam, ..)`; L1047-1052 `sheet.prepare(.., eye as f64, ..)`.
- L1118-1124 `record_packets`, then `note_world_changed`: where the corner must be taken.
- L330-393, L418-420, L1664-1688: `look`, `lump`, `bridge`, `burst`, `throw`, `heap` from `cam.pos` (f32 m of the world, into the simulation's f64).
- L963-965 `recent` / `all_cams`: camera dumps for `LV_DUMP_SLOW` / `LV_REPLAY` are f32 bit patterns and will need the corner or f64.

### `voxel-app/src/live.rs` (not on your list)
- L352-353, L370-373 `GasEye` from `camera.pos` (voxels, f64).
- L171 and L251 `held.eye: Vec3`, the last eye said: C, in the camera's coordinates.
- L359, L366 `lists(camera.pos, ..)`.
- L391 `streamer.set_camera` (m, f64).
- L396-399 `take_seen` then `set_seen`, every fourth frame: **C** (seen cells).
- L484-488 `changed(lo, hi)`: `streamer.rebuild(0, lo, hi)` and `renderer.note_changed_box(lo, hi)` with the same i64 voxels.

### `voxel-app/src/scene_sim.rs`
- L205-226 `sheet_tiles`: keys and f32 heights straight from the simulation.
- L254-272 `puffs`: L261 `origin_m = g.origin * VOXEL_M` in f64.
- L279-306 `throw_rubble`: `t.at` in f64.
- L1490-1527 `instances(.., cam: Vec3, ..)`: L1504 `rel = (pose.pos - cam.as_dvec3()).as_vec3()`, an f64 difference. A.
- L1559-1630 `look`, `spring`, `pour`, `puff`, `throw`, `heap`, `cloth`, `lump`, `bridge`: take `Vec3` f32 m.

### `voxel-app/src/main.rs`
- L562-564 `vec_f64`.
- L2898-2903 `set_camera`, `take_seen`, `set_seen`.
- L2916-2917, L2940-2941, L3744-3745 `submerged` / `clearance_vox(vec_f64(camera.pos / VOXEL_SIZE_M))`.
- L3460 `bind_world(.., world_info)`.
- L3815 `live.frame`.

### `voxel-scene/src/scene.rs` (not on your list)
- L201-205 `far_offset`.
- L497 `near_top_vox = top_vox + 2048`; L544 `far_top = top_vox + 64`.
- L552 `TreeDesc.offset: [far_offset, 0, far_offset]`; L555-560 `far: [root bits, far_offset as f32, scale, 1]`.

## Summary 1: the uniform block's position-bearing fields

| Field | Units | On a shift |
|---|---|---|
| `pos` | m from the near corner, f32 | Re-express |
| `prevPos` | the same | Re-express with the same corner as `pos`, on the same frame |
| `right`, `up`, `forward`, `prev*` | directions | No |
| `misc.y` | near root size, voxels | No |
| `misc3.y` | near corner's place in the far tree, fu; one number for x and z, none for y | Becomes a vec3 changing on either tree's shift; the far root's size given outright |
| `misc3.x`, `.z`, `.w` | root index, scale, enabled | No |
| `sunColor`, `ambUp`, `ambSide`, `ambDown` | no position, but made from the eye's altitude | Need the absolute altitude |
| `light2.y`, `light2.z` | "at rest" flags, from `prev == cam` | Hold only if the two are made from one corner |
| `tops.x` | top of near content, tv | Re-express on a near y shift; and it must cover what the window now holds |
| `tops.y` | top of far content, fu | The same for the far tree |
| `tops.z` | travel since last frame, voxels | A difference; must not see the shift |
| `tops.w` | clearance, voxels | No |
| `cloudN.y` | wind strength at the eye | From a difference against the zone centres |
| `cloudA[2].xyz` | middle of a cloud's base, m of the world, f32 | Re-express |
| `wind.w`, `wind2.w` | phases from time | Three corner phases to be added (new) |
| `wind.xy`, `wind2.y` | direction, wavenumber | No |
| `wind2.x` | sway's reach, voxels | No |
| `windZone[2].xy` | m of the world, x and z | Re-express |
| `hotLo[4].xyz`, `hotHi[4].xyz` | tv | Re-express |
| `gasLo[g].xyz` | m from the eye | No |
| `gasFrom`, `gasUpto` | cells of a grid | No |
| `gasMore[0].xyz` | the eye in the 64 m lattice | No (period 64 m) |
| `gasMore[1].xyz` | drift | No |
| `sheetMap.xy` | m from the eye | No |
| `sheetMap.z` | the eye's height in the tiles' own datum, f32 | Not the window's; must not be re-expressed unless the tiles' heights are |
| `sheetN` | sizes | No |

New numbers the shaders need, each named in its entry above:
- The eye's altitude.
- The corners in whole shift cells for each tree (integer).
- A whole part and a fraction for each noise lattice: 9 m and 47 m for each tree, and 1.7, 0.52 and 0.19 m.
- Three wind phases and two swash phases.

## Summary 2: kind-C state

| State | Written | Read | On a shift |
|---|---|---|---|
| Previous camera | `renderer.rs:1773` | `renderer.rs:1167,1342`; `reproject.glsl:19`, `raystart.glsl:154`, `gas.frag:219`; rest flags `renderer.rs:1223-1225`; travel `renderer.rs:1232` | Re-express with the camera |
| Hot boxes | `renderer.rs:1084-1098` | `renderer.rs:1290-1291`, `frame.glsl:50-61`, `resolve.comp:408` | Subtract the shift (exact) |
| `WorldInfo`: far offset and tops | `renderer.rs:877`, from `voxel-scene/src/scene.rs:497,544,555-560` | `renderer.rs:1202,1229-1231` | Re-express; tops also follow content |
| Cloud bases and wind-zone centres | `renderer.rs:974,995-998` | `renderer.rs:1250-1257,1264,1289` | Keep f64, subtract the corner each frame |
| Light cache keys | `lcFindOrInsert`: `trace.comp:557`, `mirror.comp:209`, `sheet.comp:737` | the same sites; `lcFind` at `trace.comp:574`, `mirror.comp:222`, `sheet.comp:748` | Cannot be moved (fingerprints); make keys absolute |
| Seen cells | `trace.comp:439-448`, copied `renderer.rs:1694` | `renderer.rs:1790`; `voxel-app/src/live.rs:396-399`, `voxel-app/src/main.rs:2902-2903`; `stream.rs:1119` | Say them with the corner they were drawn at (two frames back, by parity) or drop them |
| Landing heights and lines | `landing.comp:41-44` | `particle.vert:231-238` | Add the y shift, or store with no window in it |
| Particle pool | `psim.comp:95,213-270` | `psim.comp:176`, `particle.vert:123` | Pool untouched; `SimFrame.origin` (`particles.rs:822`) becomes `want - corner_m` |
| Particles' origin | `particles.rs:164,642-645` | the same | None if it stays the world's; 256 m divides 4,096 m |
| Bodies' lit keys | `bodies.rs:461` | `bodies.rs:439-442` | None if `cam` is the world's eye; else all relit |
| Last eye told to the gases | `voxel-app/src/live.rs:371` | `voxel-app/src/live.rs:370` | None if the camera is the world's |

Holding no window coordinates, so nothing to move:
- Depth and colour histories: `t_img`, `t_near`, `t_hold`, the pyramid, `beamT`, the ray list and holes (distances along a ray and pixels).
- Per-pixel mirror state: `gbuf_mirror` and `mirror_far` (albedo, normal, light, distances).
- `stamp`, and the tile lists.
- The gas image (cells of grids the simulation anchors in f64) and the lumps.
- The sheet images (tiles keyed in the simulation's lattice, heights in its y).
- The body instance buffers (eye-rel, made anew each frame) and `bodyLight` (by slot).
- The light request queue (served within its frame).

Lost by the streamer itself at a shift (part A): its `seen` key sets (`stream.rs:2024`).

## Summary 3: precision

1. **The camera.** `pc.pos` is f32 metres. Its step is 1.95 mm below 32,768 m and 3.9 mm from there to 65,536 m (1/32 and 1/16 voxel).
   - Every `ro = pc.pos.xyz / VOXEL_M` has that many bits after the point: `trace.comp:200`, `beam.comp:25`, `mirror.comp:126`, `resolve.comp:359`, `sheet.comp:729`, `bodylight.comp:33`, `body.frag:250,341`, `body.vert:69`, `landing.comp:34`.
   - The walks split it into a whole voxel and a fraction of four or five bits (`svo_walk.glsl:56-58`, `svo.glsl:341-343,510-512,707-709`). The comments there and at `reproject.glsl:12-17` already say "a millimetre or two".
   - The window's middle is exactly 2^15 m. A camera kept within 2,304 m of it straddles that boundary on every axis, so the step alternates between 1.95 and 3.9 mm as it crosses the centre planes.
   - x and z: bounded for good, never worse than at the far side of today's window and never better than 1.95 mm. The spawn (30,128 / 30,788 m) is at 1.95 mm now.
   - y: worse. Today y is about 1,354 m (step 0.12 mm, 1/512 voxel). With the window centred in y it is 2 to 4 mm.
2. **The frame of a shift.** The window-relative f32 camera is rounded on a different grid before and after (for example 35,072 m at 3.9 mm becomes 30,976 m at 1.95 mm). A camera at rest in the world is drawn from a place up to about 2 mm away from the frame before.
   - A position that is a whole multiple of 1/256 m (1/16 voxel) is exact in f32 anywhere in the window; nothing finer is, above 32,768 m.
   - Whether 2 mm shows in the forced-shift check is for that check to say: it is about 3 pixels for something half a metre from the eye at 1440p.
3. **Derived positions** are rounded again, pixel by pixel, at the same step:
   - `hp = roHit + dir*t` (`trace.comp:480,544`, `mirror.comp:128,145,195`, `sheet.comp:733`).
   - The bent ray's origin (`trace.comp:316`) and the mirrored one (`mirror.comp:145`).
   - `p = pc.pos + dir*dist` in metres (`shade.comp:101,227,277,306`).
   - `LightReq.posS`.
   - `floor(litAt / s)` for a water surface lying exactly on a voxel boundary (`trace.comp:547`, `sheet.comp:734`) falls to either side now, and will then.
4. **Ripples.** `p / 0.19` is 170,000 to 345,000 lattice cells across the window, so a step of 1/64 to 1/32 of a cell (3 to 6 mm). With whole and fraction offsets from the CPU the lattice index is exact, but the fraction is rounded differently on each side of a shift. The 19 cm ripples can therefore differ by that much on the shift's frame. Not bit-exact; the at-rest check over the lake settles whether it is inside two frames' difference. The drift (9 m, 47 m) and the wind's waves (thousands of turns at 2^-11) are far inside it.
5. **The far tree.** `roF = ro / farScale + offset` (`trace.comp:338`, `light.comp:95`, `mirror.comp:161`) is about 131,072 fu in x and z, so a step of 1/64 fu = 25 cm (12.5 cm below 2^17, which is again the far window's middle).
   - Today y is about 85 fu and all but exact. With the far window centred in y it is 12.5 to 25 cm too.
   - At the hand-over distance (about 14 km) that is a fiftieth of a pixel.
   - Far hit points and far `LightReq` positions carry the same step.
6. **Eye-relative lists** are f64 differences cast to f32, exact to the eye used: body positions (`voxel-app/src/scene_sim.rs:1504`), `gasLo` (`gas.rs:572`), `sheetMap.xy` (`sheet.rs:332-333`), the particles' box and zone (`particles.rs:276-293`), `cam_rel` (`particles.rs:818`).
   - Today that eye is the f32 camera everywhere, so they register exactly with the tree.
   - Once `Camera.pos` is f64, they must be taken from the same rounded eye the shaders get (corner plus the f32 window position), or bodies, smoke, sheets and rain sit up to 2 mm off the voxels, moving as the camera does.
7. **Sheets.** Tile heights and the eye's height are f32 metres in the simulation's y (`sheet.rs:94-109,131-135,334`). The step is 0.12 mm at 1,354 m.
   - They do not change with the window.
   - If they were ever put in window coordinates (y about 32,768 m), the image's unit (1/256 m) would equal the f32 step, and the 0.05-voxel (3.1 mm) allowances at `sheet.comp:343,380,435,478,589` would fall under it.
   - The same happens at 32 km of world height with no window at all, unless the heights are made relative.
8. **f32 metres of the world** today: cloud bases (`effects.rs:496`), wind-zone centres (`renderer.rs:997`), `SimFrame.origin` (`particles.rs:822`, a multiple of 256 m and exact), landing heights. A thousand kilometres out, the first two are good to 6 cm. Relative to the window they are good to 4 mm.
9. **Exact as they stand:** `cellPos` and every cell coordinate (whole numbers under 2^20), the light cache's `q`, the hot boxes and their shift, the tops, the far offset (multiples of 256 under 2^24), `camDelta` between two cameras in one window.
10. **The CPU.** `Camera.pos` is f32 (`types.rs:138`) and the viewer integrates it in f32 (`voxel-app/src/viewer.rs:715,875-884`). At 300 frames a second a step of 3 mm is under the float's own step beyond 32 km. Every hand-off turns that f32 into f64 (`voxel-app/src/viewer.rs:924-937,986,1039,1049`, `gas.rs:216-218`, `voxel-app/src/live.rs:352,372,391`, `headless.rs:218,236,245,291,300`, `voxel-app/src/main.rs:562`).

## Where I am not sure

- **Ripples and the 2 mm re-rounding** (precision 2 and 4): whether they are inside the at-rest measure. The forced-shift picture over the lake and at a wall half a metre off settles it.
- **Sheets and gases**: I read them as needing nothing moved. That holds only if `voxel-sim` keeps giving tile keys, heights and grid origins in the world's coordinates. I did not read `voxel-sim`.
- **The psim wander** (`psim.comp:231-232`): it jumps with the particles' 256 m origin today. Whether that is seen is a picture's to say; it is not a window fault.
- **Cells larger than a shift cell carrying a material**: I reasoned there are none (an octant of a 2^17 cell needs a ray footprint of 2^16 voxels). An assert in the CPU reference walk, if there is one, would confirm it.
