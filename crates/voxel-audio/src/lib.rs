//! Spatial mono sources mixed to a 48 kHz stereo listener.
mod output;
pub use output::{Audition, Player};
mod channel;
use channel::Channel;
mod wave;
pub use wave::{render_wave, render_wave_with};

use anyhow::{ensure, Result};
use glam::DVec3;
use std::{
    collections::{BTreeMap, VecDeque},
    path::PathBuf,
    sync::Arc,
};

pub const RATE: u32 = 48_000;

pub struct Clip {
    rate: u32,
    samples: Vec<f32>,
}

/// Sources with a cue are preloaded and silent until triggered. Named
/// cues let a host route its own events without involving the mixer in
/// game logic.
#[derive(Clone, Debug, PartialEq)]
pub enum Cue {
    Manual,
    Named {
        owner: u64,
        name: Arc<str>,
        offset: DVec3,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub id: u64,
    pub file: PathBuf,
    pub at: DVec3,
    pub gain: f32,
    pub range_m: f64,
    pub looping: bool,
    pub cue: Option<Cue>,
}

impl Source {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.cue.is_none() || !self.looping,
            "audio emitter {} cannot loop a cue",
            self.id
        );
        if let Some(Cue::Named { name, offset, .. }) = &self.cue {
            ensure!(offset.is_finite(), "invalid audio cue offset");
            ensure!(
                !name.trim().is_empty(),
                "audio emitter {} needs an event name",
                self.id
            );
        }
        ensure!(
            self.at.is_finite()
                && self.gain.is_finite()
                && self.gain >= 0.
                && self.range_m.is_finite()
                && self.range_m > 0.,
            "audio emitter {} needs a finite position, non-negative gain and positive range",
            self.id
        );
        Ok(())
    }
}

/// Start an independent copy of a loaded sound. By default it plays at
/// the source position at launch, even if the source moves afterwards.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OneShot {
    pub id: u64,
    pub at: Option<DVec3>,
    /// Offset from the next output block, in 48 kHz stereo frames.
    pub delay_frames: u32,
}

impl OneShot {
    pub fn new(id: u64) -> Self {
        Self {
            id,
            at: None,
            delay_frames: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Listener {
    pub at: DVec3,
    pub right: DVec3,
}

struct Voice {
    file: PathBuf,
    cue: Option<Cue>,
    channel: Channel,
}

pub struct Mixer {
    voices: BTreeMap<u64, Voice>,
    shots: VecDeque<Channel>,
    limit: usize,
}

impl Default for Mixer {
    fn default() -> Self {
        Self::with_one_shot_limit(128)
    }
}

impl Mixer {
    /// Limit independent one-shots separately from persistent emitters.
    /// At capacity, a new onset replaces the oldest queued copy.
    pub fn with_one_shot_limit(limit: usize) -> Self {
        Self {
            voices: BTreeMap::new(),
            shots: VecDeque::new(),
            limit,
        }
    }
    /// Preserve playheads across gain and transform edits. A newly enabled
    /// source or a changed clip starts at its first sample.
    pub fn sync(&mut self, sources: &[Source]) -> Result<()> {
        self.sync_clips(sources, |error| Err(error))
    }

    fn sync_clips(
        &mut self,
        sources: &[Source],
        mut unreadable: impl FnMut(anyhow::Error) -> Result<()>,
    ) -> Result<()> {
        let mut clips: BTreeMap<_, _> = self
            .voices
            .values()
            .map(|v| (v.file.clone(), Some(v.channel.clip.clone())))
            .collect();
        let mut next = BTreeMap::new();
        for source in sources {
            source.validate()?;
            let clip = match clips.entry(source.file.clone()) {
                std::collections::btree_map::Entry::Occupied(slot) => slot.into_mut(),
                std::collections::btree_map::Entry::Vacant(slot) => {
                    let loaded = match Clip::read(&source.file) {
                        Ok(clip) => Some(Arc::new(clip)),
                        Err(error) => {
                            unreadable(error)?;
                            None
                        }
                    };
                    slot.insert(loaded)
                }
            };
            let Some(clip) = clip.clone() else {
                continue;
            };
            let mut channel = Channel::new(source, clip);
            if let Some(old) = self.voices.get(&source.id) {
                if Arc::ptr_eq(&old.channel.clip, &channel.clip) && source.cue == old.cue {
                    channel.phase = old.channel.phase;
                }
            }
            ensure!(
                next.insert(
                    source.id,
                    Voice {
                        file: source.file.clone(),
                        cue: source.cue.clone(),
                        channel
                    }
                )
                .is_none(),
                "duplicate audio emitter {}",
                source.id
            );
        }
        self.shots.retain(|shot| {
            next.get(&shot.id)
                .is_some_and(|v| Arc::ptr_eq(&v.channel.clip, &shot.clip))
        });
        self.voices = next;
        Ok(())
    }

    pub fn playing(&self) -> bool {
        !self.shots.is_empty() || self.voices.values().any(|v| v.channel.playing())
    }

    pub fn trigger(&mut self, id: u64) -> bool {
        if let Some(voice) = self.voices.get_mut(&id) {
            voice.channel.phase = 0;
            true
        } else {
            false
        }
    }

    /// Play an independent copy without interrupting earlier copies
    /// or changing the source's playhead. No files are opened here.
    pub fn play_one_shot(&mut self, shot: OneShot) -> bool {
        let Some(voice) = self.voices.get(&shot.id) else {
            return false;
        };
        if self.limit == 0 || shot.at.is_some_and(|at| !at.is_finite()) {
            return false;
        }
        if self.shots.len() == self.limit {
            self.shots.pop_front();
        }
        self.shots.push_back(voice.channel.start(shot));
        true
    }

    pub fn one_shots(&self) -> usize {
        self.shots.len()
    }

    pub fn render(&mut self, listener: Listener, output: &mut [[f32; 2]]) {
        output.fill([0.; 2]);
        if !listener.at.is_finite() || !listener.right.is_finite() {
            return;
        }
        let listener = Listener {
            right: listener.right.normalize_or_zero(),
            ..listener
        };
        for voice in self.voices.values_mut() {
            voice.channel.mix(listener, output);
        }
        self.shots.retain_mut(|channel| {
            channel.mix(listener, output);
            channel.playing()
        });
        for frame in output {
            for s in frame {
                *s = s.clamp(-1., 1.);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn fixture(clip: &str, looping: bool) -> Source {
        Source {
            id: 17,
            file: Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/scenes/audio")
                .join(clip),
            at: DVec3::new(500_000., 0., 2.),
            gain: 1.,
            range_m: 8.,
            looping,
            cue: None,
        }
    }
    fn listener() -> Listener {
        Listener {
            at: DVec3::new(500_000., 0., 0.),
            right: DVec3::Z,
        }
    }

    #[test]
    fn loop_is_chunk_independent_and_preserves_phase_across_world_edits() -> Result<()> {
        let source = fixture("hum.wav", true);
        let mut whole = Mixer::default();
        let mut split = Mixer::default();
        whole.sync(std::slice::from_ref(&source))?;
        split.sync(std::slice::from_ref(&source))?;
        let mut expected = vec![[0.; 2]; 25_000];
        whole.render(listener(), &mut expected);
        assert!(expected.iter().all(|f| f[0] == 0.));
        assert!(expected.iter().any(|f| f[1] > 0.05));
        let mut actual = vec![[0.; 2]; expected.len()];
        for chunk in actual.chunks_mut(137) {
            split.render(listener(), chunk);
        }
        assert_eq!(expected, actual);
        assert_eq!(actual[..12000], actual[12000..24000]);
        let mut moved = source.clone();
        moved.at.z = -2.;
        split.sync(&[moved])?;
        let mut right = [[0.; 2]; 128];
        let mut left = right;
        whole.render(listener(), &mut right);
        split.render(listener(), &mut left);
        assert!(left
            .iter()
            .zip(right)
            .all(|(a, b)| a[0] == b[1] && a[1] == 0.));
        Ok(())
    }

    #[test]
    fn once_finishes_out_of_range_and_can_be_retriggered_or_reenabled() -> Result<()> {
        let mut source = fixture("chime.wav", false);
        let mut mixer = Mixer::default();
        mixer.sync(std::slice::from_ref(&source))?;
        let mut beginning = vec![[0.; 2]; 3072];
        mixer.render(listener(), &mut beginning);
        source.at.z = source.range_m + 2.;
        mixer.sync(std::slice::from_ref(&source))?;
        let mut silent = vec![[9.; 2]; 24000];
        mixer.render(listener(), &mut silent);
        assert!(silent.iter().all(|f| *f == [0.; 2]));
        source.at.z = 2.;
        mixer.sync(std::slice::from_ref(&source))?;
        mixer.render(listener(), &mut silent);
        assert!(silent.iter().all(|f| *f == [0.; 2]));
        assert!(mixer.trigger(source.id));
        mixer.render(listener(), &mut silent[..beginning.len()]);
        assert_eq!(beginning, silent[..beginning.len()]);
        mixer.sync(&[])?;
        mixer.sync(&[source])?;
        mixer.render(listener(), &mut silent[..beginning.len()]);
        assert_eq!(beginning, silent[..beginning.len()]);
        Ok(())
    }
    #[test]
    fn silent_or_initially_paused_scenes_do_not_open_a_device() {
        let mut player = Player::default();
        player.update(&Arc::from([]), listener(), false);
        player.update(&Arc::from([fixture("hum.wav", true)]), listener(), true);
        assert!(!player.started());
    }

    #[test]
    fn live_mixer_keeps_healthy_voices_and_offline_sync_remains_atomic() -> Result<()> {
        let good = fixture("hum.wav", true);
        let mut bad = fixture("missing-clip.wav", false);
        bad.id = 18;
        let sources = [good, bad];
        let mut mixer = Mixer::default();
        let mut errors = 0;
        mixer.sync_clips(&sources, |_| {
            errors += 1;
            Ok(())
        })?;
        assert_eq!(errors, 1);
        assert!(mixer.playing());
        assert!(mixer.sync(&sources).is_err());
        assert!(mixer.trigger(sources[0].id));
        assert!(!mixer.trigger(sources[1].id));
        Ok(())
    }

    #[test]
    #[ignore = "release CPU timing of 10 ms stereo blocks"]
    fn mix_cost() -> Result<()> {
        for count in [1, 32, 128] {
            let mut mixer = Mixer::default();
            let sources: Vec<_> = (0..count)
                .map(|id| {
                    let mut s = fixture("hum.wav", true);
                    s.id = id;
                    s.gain = 1. / count as f32;
                    s
                })
                .collect();
            mixer.sync(&sources)?;
            let mut block = [[0.; 2]; 480];
            let mut times = Vec::new();
            for _ in 0..400 {
                let timer = std::time::Instant::now();
                mixer.render(listener(), std::hint::black_box(&mut block));
                times.push(timer.elapsed());
            }
            times.sort();
            eprintln!(
                "{count:3} voices: 10 ms block median {:?}, p99 {:?}",
                times[200], times[395]
            );
        }
        Ok(())
    }
}
