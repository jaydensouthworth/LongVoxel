# Spatial audio

Run the audio scene to hear a chime on the right and a looping hum on the left of the yard's start view. Walking or turning changes their level and stereo position. Tab pauses playback while editing and resumes at the saved playhead.

```sh
nix develop -c cargo run --release -p voxel-app -- --view --scene audio
```

## Authoring clips and emitters

A `sound` definition names a PCM WAVE file. The file path resolves beside the scene layer that wrote the `file` field, including an override in a stronger layer. Input supports little-endian RIFF/WAVE with classic PCM format tag 1 and 16-bit integer samples in one or two channels. Stereo input is averaged to mono for spatial placement. The mixer uses linear interpolation to resample the original rate to 48 kHz.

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
