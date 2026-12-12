# Spatial audio

Run the audio scene to hear a chime on the right and a looping hum on the left of the yard's start view. Walking or turning changes their level and stereo position. Tab pauses playback while editing and resumes at the saved playhead.

```sh
nix develop -c cargo run --release -p voxel-app -- --view --scene audio
```

## Authoring clips and emitters

A `sound` definition names a PCM WAVE file. The file path resolves beside the scene layer that wrote the `file` field, including an override in a stronger layer. Input supports little-endian RIFF/WAVE with classic PCM format tag 1 and 16-bit integer samples in one or two channels. Stereo input is averaged to mono for spatial placement. The mixer accepts 48 kHz clips directly and uses linear interpolation for other input rates.

```ron
defs: {
    "sound": { "chime": (file: "chime.wav") },
},
entities: [
    (id: "bell", parts: {
        "Transform": (at: (12.0, 2.0, 4.0)),
        "AudioEmitter": (sound: "chime", playback: Once, gain: 0.55, range_m: 18.0),
    }),
],
```

Emitters use their composed scene transform, including parent rotation and scale. The active camera supplies the listener's position and right vector. Audio follows transforms authored or set through the scene API. The distance gain is `gain × max(0, 1 − distance / range_m)²`, followed by equal-power stereo panning. An inaudible voice advances its playhead as the listener moves. Overlapping sources are summed and the output is clamped to the stereo sample range.

`playback` defaults to `Once`, `gain` to 1 and `range_m` to 32. A one-shot plays when its emitter first becomes active. Disable and re-enable it, or call `Player::trigger(id)`, to play it again. `Loop` wraps at the clip boundary. Moving an emitter or changing its gain preserves its playhead. Disabling a parent also disables its emitters. The sample scene includes both playback modes and two original synthesized sounds. [Audio scene](../assets/scenes/audio/audio.scene.ron)

## Overlapping effects and footsteps

`Manual` loads a clip silently. Call `Mixer::trigger(id)` to restart the
emitter or `Mixer::play_one_shot(OneShot::new(id))` for an independent
copy. The device `Player` supports the same operations. A copy keeps the
gain, range and position it had at launch. Override `OneShot.at` for a
particular impact or set `delay_frames` to start partway into a block
or in a future block, in stereo frames at 48 kHz. Removing the emitter
or changing its file stops its copies.

The mixer limits copies to 128 by default. Use
`Mixer::with_one_shot_limit(n)` to choose a different budget. The oldest
copy gives way to a new one when full. Persistent emitters keep their
own playheads. The device accepts up to 512 queued one-shot requests
and returns false when paused, unavailable or at capacity.

`OnMarker` binds an emitter to a named [animation event](voxel-animation.md#animation-events).
Place it on the actor or one of its children. The nearest `Animated` or
`MeshActor` owns it. Several emitters may react to the same contact.

```ron
(id: "boot.left", parent: Some("courier"), parts: {
    "Transform": (at: (0.1, 0.03, -0.12)),
    "AudioEmitter": (sound: "boot.left", playback: OnMarker("foot.left"), range_m: 14.0),
}),
```

The [footsteps scene](../assets/scenes/footsteps/footsteps.scene.ron)
adds two synthesized sounds to the Courier scene. Run it in the viewer
or write five seconds of stereo PCM with these commands.

```sh
voxel --scene footsteps --view
voxel --scene footsteps --audio-out /tmp/footsteps.wav --audio-seconds 5
```

The first contact falls at 0.30 s and the second at 0.90 s. The clip
repeats about every 1.2 s. The listener hears eight contacts in this
capture. Moving the actor moves subsequent contacts, using the root
transform at query time and the emitter's authored local offset. For a
game that needs an exact posed joint, supply the joint position through
`OneShot.at`. Preview scrubbing and pausing the viewer stay silent.

A game that already collects fixed-tick events can route them directly.
Call `cues.sync(scene.audio())` on a reusable `audio::MarkerSounds` after
synchronizing the mixer. The unchanged list costs one pointer comparison.

```rust
for event in events.for_tick(tick, Some(&walkers), Some(&couriers))? {
    for shot in cues.shots(event) {
        mixer.play_one_shot(shot);
    }
}
```

For offline playback `MarkerSounds::between` collects crossings on an
advancing clock and calculates the within-block sample offsets.
`render_wave_with` exposes the start and length of each block so the
host can schedule the sounds before mixing it. Live playback starts
from the next block processed by the worker. Device buffering adds
latency.

## Rendering and device output

Render the same stereo mix to a file on a machine with no GPU or sound device. The output is 48 kHz, signed 16-bit stereo WAVE. The default listener is the scene start. Supply `--view-pos x,y,z` and `--yaw degrees` to place it elsewhere.

```sh
nix develop -c cargo run --release -p voxel-app -- --scene audio --audio-out /tmp/yard.wav --audio-seconds 1
```

The Linux viewer opens the default PulseAudio-compatible sink, including PipeWire's PulseAudio server. `PULSE_SINK` selects a sink for this process. A dedicated worker decodes clips, mixes 480-frame blocks and writes them to the device. It requests 40 ms of device buffering. An unavailable device is retried, and an unreadable clip is reported in the viewer log. The offline renderer returns an error for unreadable clips. [PulseAudio playback API](https://freedesktop.org/software/pulseaudio/doxygen/simple_8h.html)

A scene with no active audio at startup creates no worker and opens no device. The mixer shares decoded clips between emitters using the same path. Each active clip occupies four bytes per source frame plus voice state. Mixing scales with audible voices and output samples. Out-of-range voices advance once per block. After the last one-shot finishes, the worker drains the device and sleeps until another change.

On the Ryzen 7 9800X3D, one release run mixing 32 audible voices took 25.5 µs median and 30.1 µs p99 per 10 ms block. At 128 voices it took 100 µs median and 3.10 ms p99. Those timings measure the audio worker, excluding decoding and device writes. Run the same measurement with the command below.

```sh
nix develop -c cargo test --release -p voxel-audio mix_cost -- --ignored --nocapture --test-threads=1
```

Clips already at 48 kHz now mix contiguous samples directly. A pinned
release comparison on the same CPU mixed 128 audible copies of the left
boot clip on a loop. The previous mixer took 53.8–57.4 µs median and
72.4–116.9 µs p99 per 480 frames. The direct path took 7.03 µs median
and 8.31–8.68 µs p99. Each trial measured 3,000 blocks after 200 warm-up
blocks, in old, new, new, old order. The lower-rate hum still uses
interpolation. The following test measures the new independent voices.

```sh
cargo test --release -p voxel-audio --test voices measure_native_blocks -- --ignored --nocapture
```

A packaged `footsteps` player also ran against a local PulseAudio test
sink. During warm-up and a six-second foreground run, the worker opened
15 bursts of stereo output. Starts were 597–601 ms apart for the
authored 600 ms interval, and all 15 had signal on both channels.
This exercises the viewer, animation clock and device API up to the
write calls. Playback latency on physical hardware remains unmeasured.
