use anyhow::{Result, ensure};
use std::fs::File;
use std::io::BufWriter;
use std::path::Path;
use wavpack::WavpackWriter;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub channels: u16,
    pub rate: u32,
    /// 32 selects float. A value from 16 to 24 selects the precision of PCM24.
    pub bits: u8,
}

impl Format {
    pub fn validate(self) -> Result<()> {
        ensure!((1..=256).contains(&self.channels), "Invalid channel count");
        ensure!((1..=768000).contains(&self.rate), "Invalid sample rate");
        ensure!(matches!(self.bits, 16..=24 | 32), "Invalid precision");
        Ok(())
    }
}

fn pcm24(sample: f32, bits: u8) -> i32 {
    let scale = 1 << (bits - 1);
    let value = (sample * scale as f32).round() as i32;
    value.clamp(-scale, scale - 1) << (24 - bits)
}

pub struct Segment {
    encoder: WavpackWriter,
    file: File,
    format: Format,
    buffer: Vec<i32>,
    frames: u64,
}

impl Segment {
    pub fn create(path: &Path, format: Format) -> Result<Self> {
        format.validate()?;
        let file = File::create_new(path)?;
        let float = format.bits == 32;
        // WavPack buffers complete blocks. Report file errors before close returns.
        let writer = BufWriter::with_capacity(0, file.try_clone()?);
        let encoder = WavpackWriter::with_writer(writer)
            .add_sample_rate(format.rate.try_into()?)
            .add_num_channels(format.channels.into())
            .add_channel_mask(match format.channels {
                1 => 4, // Front center
                2 => 3, // Front left and front right
                _ => 0,
            })
            .add_bits_per_sample(if float { 32 } else { 24 })
            .add_bytes_per_sample(if float { 4 } else { 3 })
            .add_float_norm_exp(if float { 127 } else { 0 })
            .build()?;
        Ok(Self {
            encoder,
            file,
            format,
            buffer: Vec::new(),
            frames: 0,
        })
    }

    pub fn frames(&self) -> u64 {
        self.frames
    }

    pub fn write(&mut self, samples: &[f32]) -> Result<()> {
        let n = usize::from(self.format.channels);
        ensure!(samples.len().is_multiple_of(n), "Incomplete audio frame");
        if samples.is_empty() {
            return Ok(());
        }
        let bits = self.format.bits;
        self.buffer.clear();
        self.buffer.extend(samples.iter().map(|&s| {
            if bits == 32 {
                s.to_bits() as i32
            } else {
                pcm24(s, bits)
            }
        }));
        self.encoder.pack_samples(&mut self.buffer)?;
        self.frames += (samples.len() / n) as u64;
        Ok(())
    }

    /// A second handle, to sync the file from another thread.
    pub(crate) fn handle(&self) -> Result<File> {
        Ok(self.file.try_clone()?)
    }

    /// Writes the last block and leaves the sync to the caller.
    pub fn close(mut self) -> Result<u64> {
        ensure!(self.frames > 0, "No audio frames");
        self.encoder.close()?;
        Ok(self.frames)
    }

    pub fn finish(self) -> Result<u64> {
        let file = self.handle()?;
        let frames = self.close()?;
        file.sync_all()?;
        Ok(frames)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wavpack::WavpackReader;

    #[test]
    fn rounding_and_saturation() {
        for bits in 16..=24 {
            let half = 2f32.powi(-i32::from(bits));
            let step = 1 << (24 - bits);
            assert_eq!(pcm24(half * 0.99, bits), 0);
            assert_eq!(pcm24(half, bits), step);
            assert_eq!(pcm24(-half, bits), -step);
            assert_eq!(pcm24(1.2, bits), 8388608 - step);
            assert_eq!(pcm24(-1.2, bits), -8388608);
        }
    }

    #[test]
    fn round_trip() -> Result<()> {
        let dir = tempfile::tempdir()?;
        for channels in [1, 2, 8, 18, 64] {
            for bits in [18, 24, 32] {
                let path = dir.path().join(format!("{channels}-{bits}.wv"));
                let mut out = Segment::create(
                    &path,
                    Format {
                        channels,
                        rate: 48000,
                        bits,
                    },
                )?;
                let n = usize::from(channels);
                let samples: Vec<_> = (0..n * 4103)
                    .map(|i| ((i % 8192) as f32 - 4096.) / 4096.)
                    .collect();
                if n > 1 {
                    assert!(out.write(&samples[..n - 1]).is_err());
                }
                for block in samples.chunks(n * 389) {
                    out.write(block)?;
                }
                assert_eq!(out.finish()?, 4103);
                assert!(
                    Segment::create(
                        &path,
                        Format {
                            channels,
                            rate: 48000,
                            bits
                        }
                    )
                    .is_err()
                );
                let mut reader = WavpackReader::open(&path)?.build()?;
                assert_eq!(reader.get_num_channels()?, i32::from(channels));
                assert_eq!(reader.get_sample_rate()?, 48000);
                assert_eq!(reader.get_num_samples()?, 4103);
                let mut decoded = vec![0; samples.len()];
                assert_eq!(reader.unpack_samples(&mut decoded)?, 4103);
                assert_eq!(reader.get_num_errors()?, 0);
                for (i, (value, s)) in decoded.into_iter().zip(samples).enumerate() {
                    let expected = if bits == 32 {
                        s.to_bits() as i32
                    } else {
                        (s * 8388608.) as i32
                    };
                    assert_eq!(
                        value, expected,
                        "channel count {channels}, bits {bits}, sample {i}"
                    );
                }
            }
        }
        Ok(())
    }
}
