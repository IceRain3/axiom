//! Host-side creation and decoding of clips. Short ones are in memory, long
//! ones are read from their file while they play.
use crate::decode::Decoder;
use crate::{valid_rate, MAX_TOTAL_SAMPLES};
use axiom_core::{Error, Result};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Largest file that is read into memory.
const MAX_BYTES: u64 = 64 * 1024 * 1024;
/// A longer recording than this many seconds is read while it plays.
const LONG: f64 = 10.0;

/// Audio file extensions [`Clip::load`] decodes.
pub const CLIP_EXTENSIONS: [&str; 4] = ["wav", "ogg", "mp3", "flac"];

#[derive(Clone)]
pub struct Clip {
    pub(crate) rate: u32,
    /// Shared: a copy of a clip is as good as free.
    pub(crate) samples: Arc<Vec<f32>>,
    /// The file of a long one, and its length in samples.
    pub(crate) file: Option<(Arc<PathBuf>, u64)>,
}

impl Clip {
    pub fn new(rate: u32, samples: Vec<f32>) -> Result<Self> {
        if !valid_rate(rate)
            || samples.is_empty()
            || samples.iter().any(|sample| !(-1.0..=1.0).contains(sample))
        {
            return Err(Error("invalid audio clip".into()));
        }
        if samples.len() > MAX_TOTAL_SAMPLES {
            return Err(Error(format!(
                "a clip in memory has at most {MAX_TOTAL_SAMPLES} samples, this one {}: play it from its file",
                samples.len()
            )));
        }
        Ok(Self {
            rate,
            samples: Arc::new(samples),
            file: None,
        })
    }

    pub fn sample_rate(&self) -> u32 {
        self.rate
    }

    /// The samples in memory: none of a long recording.
    pub fn samples(&self) -> &[f32] {
        &self.samples
    }

    /// Whether it is read from its file while it plays.
    pub fn is_stream(&self) -> bool {
        self.file.is_some()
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
        Self::whole(Decoder::wav_bytes(bytes.to_vec())?)
    }

    /// Decode Ogg Vorbis, MP3 or FLAC (any channel count, downmixed to
    /// mono). Host-side only: never call from a device callback.
    pub fn from_compressed(bytes: Vec<u8>, extension: &str) -> Result<Self> {
        if bytes.len() as u64 > MAX_BYTES {
            return Err(Error("audio file exceeds byte limit".into()));
        }
        Self::whole(Decoder::packet_bytes(bytes, extension)?)
    }

    fn whole(mut decoder: Decoder) -> Result<Self> {
        let mut samples = Vec::new();
        while samples.len() <= MAX_TOTAL_SAMPLES && decoder.read(1 << 16, &mut samples)? {}
        Self::new(decoder.rate, samples)
    }

    /// A WAV, Ogg Vorbis, MP3 or FLAC file by its extension. A long one, or
    /// one that does not tell its length, is only opened.
    pub fn load(path: &Path) -> Result<Self> {
        let mut decoder = Decoder::open(path)?;
        let short = (LONG * f64::from(decoder.rate)) as usize;
        if decoder.frames.is_none_or(|frames| frames <= short as u64) {
            let mut samples = Vec::new();
            while samples.len() <= short {
                if !decoder.read(1 << 14, &mut samples)? {
                    return Self::new(decoder.rate, samples);
                }
            }
            // Longer than it said: find out how long.
            let mut frames = samples.len() as u64;
            loop {
                samples.clear();
                let more = decoder.read(1 << 16, &mut samples)?;
                frames += samples.len() as u64;
                if !more {
                    break;
                }
            }
            decoder.frames = Some(frames);
        }
        // The beginning at least can be read.
        let frames = decoder.frames.unwrap_or_default();
        let mut decoder = Decoder::open(path)?;
        let mut samples = Vec::new();
        decoder.read(1, &mut samples)?;
        if samples.is_empty() {
            return Err(Error("the recording is empty".into()));
        }
        Ok(Self {
            rate: decoder.rate,
            samples: Default::default(),
            file: Some((Arc::new(path.to_owned()), frames)),
        })
    }

    /// Length in seconds.
    pub fn seconds(&self) -> f32 {
        let samples = match &self.file {
            Some((_, frames)) => *frames,
            None => self.samples.len() as u64,
        };
        (samples as f64 / f64::from(self.rate)) as f32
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
    use std::io::Cursor;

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
    fn compressed_formats_decode_to_mono() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/audio");
        for extension in ["ogg", "mp3", "flac"] {
            let clip = Clip::load(&root.join(format!("tone.{extension}"))).unwrap();
            assert_eq!(clip.sample_rate(), 44100, "{extension}");
            // 0.25 s, give or take encoder padding.
            assert!(
                (0.2..0.35).contains(&clip.seconds()),
                "{extension}: {}",
                clip.seconds()
            );
            assert!(
                clip.samples().iter().any(|sample| sample.abs() > 0.05),
                "{extension} is silent"
            );
        }
        assert!(Clip::load(&root.join("gate.json")).is_err());
        assert!(Clip::from_compressed(b"not audio".to_vec(), "ogg").is_err());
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
