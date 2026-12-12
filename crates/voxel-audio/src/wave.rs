//! Little-endian PCM WAVE input and 48 kHz stereo WAVE output.
use super::{Clip, Listener, Mixer, RATE};
use anyhow::{ensure, Context, Result};
use std::{
    fs::File,
    io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    path::Path,
};

impl Clip {
    pub fn read(path: &Path) -> Result<Self> {
        let file =
            File::open(path).with_context(|| format!("opening audio clip {}", path.display()))?;
        let len = file.metadata()?.len();
        Self::decode(BufReader::new(file), len)
            .with_context(|| format!("reading audio clip {}", path.display()))
    }

    /// Decode exactly the contents of an imported WAVE revision.
    pub fn from_wave(bytes: &[u8]) -> Result<Self> {
        Self::decode(std::io::Cursor::new(bytes), bytes.len() as u64)
    }

    pub fn sample_rate(&self) -> u32 {
        self.rate
    }

    /// Mono source samples at their original rate, before spatial mixing.
    pub fn samples(&self) -> &[f32] {
        &self.samples
    }

    fn decode(mut input: impl Read + Seek, len: u64) -> Result<Self> {
        let mut head = [0; 12];
        input.read_exact(&mut head)?;
        ensure!(
            &head[..4] == b"RIFF" && &head[8..] == b"WAVE",
            "expected RIFF WAVE"
        );
        let end = 8 + u32::from_le_bytes(head[4..8].try_into()?) as u64;
        ensure!((12..=len).contains(&end), "invalid RIFF length");
        let (mut format, mut data) = (None, None);
        let mut pos = 12;
        while pos < end {
            ensure!(end - pos >= 8, "truncated WAVE chunk header");
            let mut header = [0; 8];
            input.read_exact(&mut header)?;
            let size = u64::from(u32::from_le_bytes(header[4..].try_into()?));
            pos += 8;
            let next = pos + size + size % 2;
            ensure!(next <= end, "truncated WAVE chunk");
            match &header[..4] {
                b"fmt " => {
                    ensure!(format.is_none() && size >= 16, "invalid WAVE format chunk");
                    let mut fields = [0; 16];
                    input.read_exact(&mut fields)?;
                    let word = |i| u16::from_le_bytes([fields[i], fields[i + 1]]);
                    let rate = u32::from_le_bytes(fields[4..8].try_into()?);
                    let channels = word(2);
                    ensure!(
                        word(0) == 1 && word(14) == 16,
                        "expected 16-bit integer PCM"
                    );
                    ensure!(
                        channels == 1 || channels == 2,
                        "expected mono or stereo PCM"
                    );
                    ensure!(
                        rate > 0 && word(12) == channels * 2,
                        "invalid PCM rate or frame size"
                    );
                    format = Some((channels, rate));
                }
                b"data" => {
                    ensure!(data.is_none(), "multiple WAVE data chunks");
                    data = Some((pos, size));
                }
                _ => {}
            }
            input.seek(SeekFrom::Start(next))?;
            pos = next;
        }
        let (channels, rate) = format.context("missing WAVE format chunk")?;
        let (offset, bytes) = data.context("missing WAVE data chunk")?;
        let width = usize::from(channels) * 2;
        ensure!(
            bytes > 0 && bytes % width as u64 == 0,
            "partial or empty WAVE frame"
        );
        let frames = usize::try_from(bytes / width as u64)?;
        let mut samples = Vec::new();
        samples.try_reserve_exact(frames)?;
        input.seek(SeekFrom::Start(offset))?;
        let mut block = [0; 8192];
        let mut left = bytes;
        while left > 0 {
            let n = left.min(block.len() as u64) as usize;
            input.read_exact(&mut block[..n])?;
            for frame in block[..n].chunks_exact(width) {
                let total: i32 = frame
                    .chunks_exact(2)
                    .map(|s| i32::from(i16::from_le_bytes([s[0], s[1]])))
                    .sum();
                samples.push(total as f32 / (32768. * f32::from(channels)));
            }
            left -= n as u64;
        }
        Ok(Self { samples, rate })
    }
}

/// Render through the same mixer and sample clock used by the output worker.
pub fn render_wave(path: &Path, mixer: &mut Mixer, listener: Listener, frames: u32) -> Result<()> {
    render_wave_with(path, mixer, listener, frames, |_, _, _| Ok(()))
}

/// Before each output block a game can schedule one-shots or update
/// sources. The callback receives the start frame and the block length.
pub fn render_wave_with(
    path: &Path,
    mixer: &mut Mixer,
    listener: Listener,
    frames: u32,
    mut prepare: impl FnMut(&mut Mixer, u32, u32) -> Result<()>,
) -> Result<()> {
    let bytes = frames.checked_mul(4).context("output exceeds RIFF size")?;
    let riff = bytes.checked_add(36).context("output exceeds RIFF size")?;
    let mut out = BufWriter::new(File::create(path)?);
    out.write_all(b"RIFF")?;
    out.write_all(&riff.to_le_bytes())?;
    out.write_all(b"WAVEfmt ")?;
    out.write_all(&16u32.to_le_bytes())?;
    out.write_all(&1u16.to_le_bytes())?;
    out.write_all(&2u16.to_le_bytes())?;
    out.write_all(&RATE.to_le_bytes())?;
    out.write_all(&(4 * RATE).to_le_bytes())?;
    out.write_all(&4u16.to_le_bytes())?;
    out.write_all(&16u16.to_le_bytes())?;
    out.write_all(b"data")?;
    out.write_all(&bytes.to_le_bytes())?;
    let mut left = frames as usize;
    let mut block = [[0.; 2]; 1024];
    while left > 0 {
        let n = left.min(block.len());
        prepare(mixer, frames - left as u32, n as u32)?;
        mixer.render(listener, &mut block[..n]);
        for frame in &block[..n] {
            for &sample in frame {
                out.write_all(&((sample * 32768.).round() as i16).to_le_bytes())?;
            }
        }
        left -= n;
    }
    out.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn padded_chunks_stereo_downmix_and_invalid_headers() {
        let mut wav = b"RIFF\0\0\0\0WAVEJUNK\x01\0\0\0ABfmt \x10\0\0\0\x01\0\x02\0".to_vec();
        wav.extend(24_000u32.to_le_bytes());
        wav.extend(96_000u32.to_le_bytes());
        wav.extend([4, 0, 16, 0]);
        wav.extend(b"data\x08\0\0\0");
        for s in [16384i16, 0, -16384, 16384] {
            wav.extend(s.to_le_bytes());
        }
        let size = wav.len() as u32 - 8;
        wav[4..8].copy_from_slice(&size.to_le_bytes());
        let decode = |bytes: &[u8]| Clip::decode(Cursor::new(bytes), bytes.len() as u64);
        let clip = decode(&wav).unwrap();
        assert_eq!(clip.rate, 24000);
        assert_eq!(clip.samples, [0.25, 0.]);
        assert!(decode(&wav[..wav.len() - 1]).is_err());
        let fmt = wav.windows(4).position(|p| p == b"fmt ").unwrap() + 8;
        wav[fmt] = 3;
        assert!(decode(&wav).is_err());
    }
}
