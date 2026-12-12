use super::{Clip, Listener, OneShot, Source, RATE};
use glam::DVec3;
use std::sync::Arc;

/// Playback data only. Playing a copy shares samples without cloning
/// the source path, decoding, or resolving a scene component.
pub(super) struct Channel {
    pub id: u64,
    pub clip: Arc<Clip>,
    /// Fractional source frame in units of 1 / output sample rate.
    pub phase: u64,
    delay: u32,
    at: DVec3,
    gain: f32,
    range_m: f64,
    looping: bool,
}

impl Channel {
    pub fn new(source: &Source, clip: Arc<Clip>) -> Self {
        Self {
            id: source.id,
            phase: if source.cue.is_some() { clip.end() } else { 0 },
            clip,
            delay: 0,
            at: source.at,
            gain: source.gain,
            range_m: source.range_m,
            looping: source.looping,
        }
    }

    pub fn start(&self, shot: OneShot) -> Self {
        Self {
            id: self.id,
            clip: self.clip.clone(),
            phase: 0,
            delay: shot.delay_frames,
            at: shot.at.unwrap_or(self.at),
            gain: self.gain,
            range_m: self.range_m,
            looping: false,
        }
    }

    pub fn playing(&self) -> bool {
        self.looping || self.phase < self.clip.end()
    }

    pub fn mix(&mut self, listener: Listener, output: &mut [[f32; 2]]) {
        let clip = &self.clip;
        let end = clip.end();
        if self.looping {
            self.phase %= end;
        }
        if self.phase == end {
            return;
        }
        let skip = (self.delay as usize).min(output.len());
        self.delay -= skip as u32;
        let output = &mut output[skip..];
        if output.is_empty() {
            return;
        }
        let offset = self.at - listener.at;
        let distance = offset.length();
        let level = self.gain * ((1. - distance / self.range_m).clamp(0., 1.) as f32).powi(2);
        let advance = u64::from(clip.rate);
        if level == 0. {
            let next = self.phase + output.len() as u64 * advance;
            self.phase = if self.looping {
                next % end
            } else {
                next.min(end)
            };
            return;
        }
        let pan = if distance > 0. {
            (offset.dot(listener.right) / distance).clamp(-1., 1.) as f32
        } else {
            0.
        };
        let gains = [
            level * ((1. - pan) * 0.5).sqrt(),
            level * ((1. + pan) * 0.5).sqrt(),
        ];
        if clip.rate == RATE {
            self.mix_native(gains, output);
            return;
        }
        for frame in output {
            let i = (self.phase / u64::from(RATE)) as usize;
            let frac = (self.phase % u64::from(RATE)) as f32 / RATE as f32;
            let next = if i + 1 < clip.samples.len() {
                i + 1
            } else if self.looping {
                0
            } else {
                i
            };
            let sample = clip.samples[i] + frac * (clip.samples[next] - clip.samples[i]);
            frame[0] += sample * gains[0];
            frame[1] += sample * gains[1];
            self.phase += advance;
            if self.phase >= end {
                if self.looping {
                    self.phase %= end;
                } else {
                    self.phase = end;
                    break;
                }
            }
        }
    }

    // With a 48 kHz clip the cursor stays integral. Each stretch up to
    // a loop boundary can mix contiguous slices with no resampling.
    fn mix_native(&mut self, gains: [f32; 2], mut output: &mut [[f32; 2]]) {
        let samples = &self.clip.samples;
        let mut i = (self.phase / u64::from(RATE)) as usize;
        while !output.is_empty() {
            let n = output.len().min(samples.len() - i);
            let (chunk, tail) = output.split_at_mut(n);
            for (frame, sample) in chunk.iter_mut().zip(&samples[i..i + n]) {
                frame[0] += sample * gains[0];
                frame[1] += sample * gains[1];
            }
            output = tail;
            i += n;
            if i == samples.len() {
                if !self.looping {
                    break;
                }
                i = 0;
            }
        }
        self.phase = i as u64 * u64::from(RATE);
    }
}

impl Clip {
    fn end(&self) -> u64 {
        self.samples.len() as u64 * u64::from(RATE)
    }
}
