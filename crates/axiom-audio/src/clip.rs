//! Host-side bounded clip creation and WAV decoding.
use crate::valid_rate;
use axiom_core::{Error, Result};
use std::io::{Cursor, Read};
use std::path::Path;

const MAX_BYTES: u64 = 16 * 1024 * 1024;
const MAX_SECONDS: u32 = 30;

pub struct Clip {
    pub(crate) rate: u32,
    pub(crate) samples: Vec<f32>,
}

impl Clip {
    pub fn new(rate: u32, samples: Vec<f32>) -> Result<Self> {
        if !valid_rate(rate)
            || samples.is_empty()
            || samples.len() > (rate * MAX_SECONDS) as usize
            || samples.iter().any(|sample| !(-1.0..=1.0).contains(sample))
        {
            return Err(Error("invalid audio clip".into()));
        }
        Ok(Self { rate, samples })
    }

    pub fn sample_rate(&self) -> u32 {
        self.rate
    }

    pub fn samples(&self) -> &[f32] {
        &self.samples
    }

    pub fn tone(rate: u32, hz: f32, seconds: f32) -> Result<Self> {
        if !valid_rate(rate) || !(20.0..=2000.0).contains(&hz) || !(0.02..=10.0).contains(&seconds)
        {
            return Err(Error("invalid tone parameters".into()));
        }
        let count = (seconds * rate as f32).round() as usize;
        let fade = (rate as f32 * 0.005).max(1.0);
        let samples = (0..count)
            .map(|i| {
                let envelope = (i.min(count - 1 - i) as f32 / fade).min(1.0);
                let phase = std::f32::consts::TAU * hz * i as f32 / rate as f32;
                phase.sin() * envelope * 0.25
            })
            .collect();
        Self::new(rate, samples)
    }

    /// WAV PCM or IEEE float, one or two channels. Stereo is downmixed to mono.
    pub fn from_wav(bytes: &[u8]) -> Result<Self> {
        if bytes.len() as u64 > MAX_BYTES {
            return Err(Error("WAV exceeds byte limit".into()));
        }
        let mut reader =
            hound::WavReader::new(Cursor::new(bytes)).map_err(|e| Error(e.to_string()))?;
        let spec = reader.spec();
        if !valid_rate(spec.sample_rate)
            || !(1..=2).contains(&spec.channels)
            || reader.duration() == 0
            || reader.duration() > spec.sample_rate * MAX_SECONDS
        {
            return Err(Error("unsupported WAV rate, channels or duration".into()));
        }
        let mut mono = Vec::with_capacity(reader.duration() as usize);
        let mut sum = 0.0;
        let mut channels = 0;
        let mut push = |sample: f32| -> Result<()> {
            if !(-1.0..=1.0).contains(&sample) {
                return Err(Error("invalid WAV sample".into()));
            }
            sum += sample;
            channels += 1;
            if channels == spec.channels {
                mono.push(sum / f32::from(channels));
                sum = 0.0;
                channels = 0;
            }
            Ok(())
        };
        match spec.sample_format {
            hound::SampleFormat::Int => {
                if !matches!(spec.bits_per_sample, 8 | 16 | 24 | 32) {
                    return Err(Error("unsupported WAV PCM bit depth".into()));
                }
                let scale = (1u64 << (spec.bits_per_sample - 1)) as f32;
                for sample in reader.samples::<i32>() {
                    push(sample.map_err(|e| Error(e.to_string()))? as f32 / scale)?;
                }
            }
            hound::SampleFormat::Float => {
                for sample in reader.samples::<f32>() {
                    push(sample.map_err(|e| Error(e.to_string()))?)?;
                }
            }
        }
        if channels != 0 || mono.len() != reader.duration() as usize {
            return Err(Error("incomplete WAV frame data".into()));
        }
        Self::new(spec.sample_rate, mono)
    }

    pub fn load_wav(path: &Path) -> Result<Self> {
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .map_err(|e| Error(e.to_string()))?
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| Error(e.to_string()))?;
        Self::from_wav(&bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_downmix_and_validation() {
        let mut bytes = Cursor::new(Vec::new());
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 48000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::new(&mut bytes, spec).unwrap();
        for sample in [16384i16, -16384, 8192, 8192] {
            writer.write_sample(sample).unwrap();
        }
        writer.finalize().unwrap();
        let clip = Clip::from_wav(&bytes.into_inner()).unwrap();
        assert_eq!(clip.samples(), &[0.0, 0.25]);
        assert_eq!(clip.sample_rate(), 48000);
        assert!(Clip::from_wav(b"invalid").is_err());
        assert!(Clip::new(48000, vec![f32::NAN]).is_err());
    }

    #[test]
    fn generated_tone_has_faded_endpoints() {
        let clip = Clip::tone(48000, 440.0, 0.1).unwrap();
        assert_eq!(clip.samples().len(), 4800);
        assert_eq!(clip.samples()[0], 0.0);
        assert_eq!(*clip.samples().last().unwrap(), 0.0);
        assert!(clip.samples().iter().all(|sample| sample.abs() <= 0.25));
        assert!(Clip::tone(0, 440.0, 0.1).is_err());
    }
}
