//! Audio files read piece by piece, as mono samples.
use crate::{valid_rate, CLIP_EXTENSIONS};
use axiom_core::{Error, Result};
use std::fs::File;
use std::io::{BufReader, Cursor, Read, Seek};
use std::path::Path;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{Decoder as Codec, DecoderOptions};
use symphonia::core::errors::Error as Failure;
use symphonia::core::formats::{FormatOptions, FormatReader};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

trait Bytes: Read + Seek + Send {}
impl<T: Read + Seek + Send> Bytes for T {}

pub(crate) struct Decoder {
    pub rate: u32,
    /// Samples of one channel, as far as the file tells.
    pub frames: Option<u64>,
    body: Body,
}

enum Body {
    Wav(Box<hound::WavReader<Box<dyn Bytes>>>),
    Packets(Box<Packets>),
}

struct Packets {
    format: Box<dyn FormatReader>,
    codec: Box<dyn Codec>,
    track: u32,
    buffer: Option<SampleBuffer<f32>>,
}

fn text(error: impl std::fmt::Display) -> Error {
    Error(error.to_string())
}

fn failure(error: Failure) -> Error {
    Error(format!("cannot decode audio: {error}"))
}

impl Decoder {
    /// A WAV, Ogg Vorbis, MP3 or FLAC file, by its extension.
    pub fn open(path: &Path) -> Result<Self> {
        let extension = path
            .extension()
            .and_then(|extension| extension.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        if !CLIP_EXTENSIONS.contains(&extension.as_str()) {
            return Err(Error(format!(
                "unsupported audio file; use {}",
                CLIP_EXTENSIONS.join(", ")
            )));
        }
        let file = File::open(path).map_err(text)?;
        if extension == "wav" {
            Self::wav(Box::new(BufReader::new(file)))
        } else {
            Self::packets(Box::new(file), &extension)
        }
    }

    pub fn wav_bytes(bytes: Vec<u8>) -> Result<Self> {
        Self::wav(Box::new(Cursor::new(bytes)))
    }

    pub fn packet_bytes(bytes: Vec<u8>, extension: &str) -> Result<Self> {
        Self::packets(Box::new(Cursor::new(bytes)), extension)
    }

    fn wav(bytes: Box<dyn Bytes>) -> Result<Self> {
        let reader = hound::WavReader::new(bytes).map_err(text)?;
        let spec = reader.spec();
        if !valid_rate(spec.sample_rate)
            || !(1..=2).contains(&spec.channels)
            || reader.duration() == 0
        {
            return Err(Error("unsupported WAV rate, channels or duration".into()));
        }
        if spec.sample_format == hound::SampleFormat::Int
            && !matches!(spec.bits_per_sample, 8 | 16 | 24 | 32)
        {
            return Err(Error("unsupported WAV PCM bit depth".into()));
        }
        Ok(Self {
            rate: spec.sample_rate,
            frames: Some(u64::from(reader.duration())),
            body: Body::Wav(Box::new(reader)),
        })
    }

    fn packets(source: Box<dyn MediaSource>, extension: &str) -> Result<Self> {
        let mut hint = Hint::new();
        hint.with_extension(extension);
        let probed = symphonia::default::get_probe()
            .format(
                &hint,
                MediaSourceStream::new(source, Default::default()),
                &FormatOptions::default(),
                &MetadataOptions::default(),
            )
            .map_err(failure)?;
        let format = probed.format;
        let track = format
            .default_track()
            .ok_or_else(|| Error("audio file has no audio track".into()))?;
        let params = &track.codec_params;
        let rate = params
            .sample_rate
            .ok_or_else(|| Error("audio file has no sample rate".into()))?;
        if !valid_rate(rate) {
            return Err(Error("unsupported audio sample rate".into()));
        }
        let codec = symphonia::default::get_codecs()
            .make(params, &DecoderOptions::default())
            .map_err(failure)?;
        Ok(Self {
            rate,
            frames: params.n_frames,
            body: Body::Packets(Box::new(Packets {
                track: track.id,
                codec,
                format,
                buffer: None,
            })),
        })
    }

    /// Append at least `count` samples; false once the file has no more.
    pub fn read(&mut self, count: usize, mono: &mut Vec<f32>) -> Result<bool> {
        let wanted = mono.len() + count;
        match &mut self.body {
            Body::Wav(reader) => read_wav(reader, wanted, mono),
            Body::Packets(packets) => packets.read(wanted, mono),
        }
    }
}

fn read_wav(
    reader: &mut hound::WavReader<Box<dyn Bytes>>,
    wanted: usize,
    mono: &mut Vec<f32>,
) -> Result<bool> {
    let spec = reader.spec();
    let scale = match spec.sample_format {
        hound::SampleFormat::Int => (1u64 << (spec.bits_per_sample - 1)) as f32,
        hound::SampleFormat::Float => 1.0,
    };
    while mono.len() < wanted {
        let mut sum = 0.0;
        for channel in 0..spec.channels {
            let sample = match spec.sample_format {
                hound::SampleFormat::Int => reader
                    .samples::<i32>()
                    .next()
                    .map(|sample| sample.map(|sample| sample as f32 / scale)),
                hound::SampleFormat::Float => reader.samples::<f32>().next(),
            };
            let Some(sample) = sample else {
                return if channel == 0 {
                    Ok(false)
                } else {
                    Err(Error("incomplete WAV frame data".into()))
                };
            };
            let sample = sample.map_err(text)?;
            if !(-1.0..=1.0).contains(&sample) {
                return Err(Error("invalid WAV sample".into()));
            }
            sum += sample;
        }
        mono.push(sum / f32::from(spec.channels));
    }
    Ok(true)
}

impl Packets {
    fn read(&mut self, wanted: usize, mono: &mut Vec<f32>) -> Result<bool> {
        while mono.len() < wanted {
            let packet = match self.format.next_packet() {
                Ok(packet) => packet,
                Err(Failure::IoError(error))
                    if error.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    return Ok(false)
                }
                Err(Failure::ResetRequired) => return Ok(false),
                Err(other) => return Err(failure(other)),
            };
            if packet.track_id() != self.track {
                continue;
            }
            let decoded = match self.codec.decode(&packet) {
                Ok(decoded) => decoded,
                // A damaged packet is skipped, like players do.
                Err(Failure::DecodeError(_)) => continue,
                Err(other) => return Err(failure(other)),
            };
            let channels = decoded.spec().channels.count().max(1);
            let new = || SampleBuffer::new(decoded.capacity() as u64, *decoded.spec());
            let buffer = self.buffer.get_or_insert_with(new);
            if buffer.capacity() < decoded.capacity() * channels {
                *buffer = new();
            }
            buffer.copy_interleaved_ref(decoded);
            for frame in buffer.samples().chunks(channels) {
                let sum: f32 = frame.iter().sum();
                mono.push((sum / channels as f32).clamp(-1.0, 1.0));
            }
        }
        Ok(true)
    }
}
