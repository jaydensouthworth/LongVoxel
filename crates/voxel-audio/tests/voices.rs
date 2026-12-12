use anyhow::Result;
use glam::DVec3;
use std::path::Path;
use voxel_audio::{Cue, Listener, Mixer, OneShot, Source, RATE};

fn ear() -> Listener {
    Listener {
        at: DVec3::new(-2_000_000., 10., 2_000_000.),
        right: DVec3::X,
    }
}
fn sound() -> Source {
    Source {
        id: 7,
        file: Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/scenes/footsteps/left.wav"),
        at: ear().at + DVec3::X,
        range_m: 2.,
        gain: 1.,
        looping: false,
        cue: Some(Cue::Manual),
    }
}
fn loaded(voice: &Source) -> Result<Mixer> {
    let mut mixer = Mixer::default();
    mixer.sync(std::slice::from_ref(voice))?;
    Ok(mixer)
}
fn play(mixer: &mut Mixer, len: usize, block: usize) -> Vec<[f32; 2]> {
    let mut samples = vec![[0., 0.]; len];
    for chunk in samples.chunks_mut(block) {
        mixer.render(ear(), chunk);
    }
    samples
}

#[test]
fn native_rate_mixing_preserves_every_pcm_sample_and_loop_boundary() -> Result<()> {
    let mut s = sound();
    s.cue = None;
    s.looping = true;
    let wav = std::fs::read(&s.file)?;
    let samples: Vec<f32> = wav[44..]
        .chunks_exact(2)
        .map(|p| f32::from(i16::from_le_bytes([p[0], p[1]])) / 32768.)
        .collect();
    let n = 3 * samples.len() + 3;
    let expected: Vec<_> = samples
        .iter()
        .cycle()
        .take(n)
        .map(|&v| [0., v * 0.25])
        .collect();
    for block in [1, 123, samples.len(), n] {
        assert_eq!(play(&mut loaded(&s)?, n, block), expected);
    }
    Ok(())
}

#[test]
fn two_independent_onsets_overlap_at_exact_offsets_across_device_blocks() -> Result<()> {
    for (path, length) in [
        ("footsteps/left.wav", RATE as usize / 5),
        ("audio/chime.wav", 24_000),
    ] {
        let mut s = sound();
        s.file = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/scenes")
            .join(path);
        let mut mixer = loaded(&s)?;
        assert!(!mixer.playing());
        assert_eq!(play(&mut mixer, 128, 64), vec![[0., 0.]; 128]);
        let mut reference = loaded(&s)?;
        assert!(reference.trigger(s.id));
        let single = play(&mut reference, length, 103);
        assert!(!reference.playing());
        assert!(single.iter().any(|v| v[1].abs() > 0.01));
        let mut expected = vec![[0.; 2]; length + 1280];
        for (delay, side) in [(480, 1), (1177, 0), (1280, 1)] {
            let mut shot = OneShot::new(s.id);
            shot.delay_frames = delay;
            if side == 0 {
                shot.at = Some(ear().at - DVec3::X);
            }
            assert!(mixer.play_one_shot(shot));
            for (dest, frame) in expected[delay as usize..].iter_mut().zip(&single) {
                dest[side] += frame[1];
            }
        }
        assert_eq!(mixer.one_shots(), 3);
        // A scene move does not drag the sound of a previous impact.
        s.at = ear().at + DVec3::Z * 1e4;
        mixer.sync(&[s])?;
        assert_eq!(play(&mut mixer, expected.len(), 480), expected);
        assert_eq!(mixer.one_shots(), 0);
        assert!(!mixer.playing());
    }
    Ok(())
}

#[test]
fn burst_budget_and_emitter_replacement_cancel_old_voices() -> Result<()> {
    let mut s = sound();
    let mut mixer = Mixer::with_one_shot_limit(2);
    mixer.sync(std::slice::from_ref(&s))?;
    assert!(!mixer.play_one_shot(OneShot::new(8)));
    let mut shot = OneShot::new(s.id);
    assert!(mixer.play_one_shot(shot));
    shot.at = Some(ear().at - DVec3::X);
    assert!(mixer.play_one_shot(shot));
    assert!(mixer.play_one_shot(shot));
    assert_eq!(mixer.one_shots(), 2);
    shot.at = Some(DVec3::NAN);
    assert!(!mixer.play_one_shot(shot));
    let audio = play(&mut mixer, 512, 137);
    assert!(audio.iter().all(|f| f[1] == 0.) && audio.iter().any(|f| f[0] != 0.));
    let mut bad = s.clone();
    bad.looping = true;
    assert!(mixer.sync(&[bad]).is_err());
    assert_eq!(mixer.one_shots(), 2);
    s.file.set_file_name("right.wav");
    mixer.sync(std::slice::from_ref(&s))?;
    assert!(!mixer.playing());
    assert!(mixer.play_one_shot(OneShot::new(s.id)));
    mixer.sync(&[])?;
    assert!(!mixer.playing());
    let mut disabled = Mixer::with_one_shot_limit(0);
    disabled.sync(std::slice::from_ref(&s))?;
    assert!(!disabled.play_one_shot(OneShot::new(s.id)));
    Ok(())
}

#[test]
#[ignore = "CPU timing, use release mode"]
fn measure_native_blocks() -> Result<()> {
    let s = sound();
    for n in [1, 32, 128] {
        let mut mixer = loaded(&s)?;
        let mut times = Vec::with_capacity(3000);
        let mut block = [[0.; 2]; 480];
        for i in 0..3200 {
            if i % 20 == 0 {
                for _ in 0..n {
                    assert!(mixer.play_one_shot(OneShot::new(s.id)));
                }
            }
            let start = std::time::Instant::now();
            mixer.render(ear(), &mut block);
            std::hint::black_box(&block);
            if i >= 200 {
                times.push(start.elapsed().as_nanos());
            }
        }
        times.sort_unstable();
        eprintln!(
            "48 kHz, {n} voices, 480 frames, median {} ns p99 {} ns max {} ns",
            times[1500], times[2970], times[2999]
        );
    }
    Ok(())
}
