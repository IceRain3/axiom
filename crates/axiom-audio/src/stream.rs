//! Long recordings, read while they play. A thread reads ahead and hands
//! blocks to the mixer, which neither waits nor allocates nor frees: used
//! blocks and streams go back to be freed elsewhere.
use crate::decode::Decoder;
use axiom_core::{Error, Result};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TryRecvError};
use std::sync::{Mutex, PoisonError};

/// Samples of a block, at least, and how many are read ahead: about a
/// second and a half at 48 kHz.
const BLOCK: usize = 8192;
#[cfg_attr(not(feature = "output"), allow(dead_code))]
const AHEAD: usize = 8;

/// A block; the last one of a stream may be short or empty.
#[derive(Default)]
struct Block {
    samples: Vec<f32>,
    last: bool,
}

/// Reads a file over and over, or once.
struct Reader {
    path: PathBuf,
    looping: bool,
    decoder: Decoder,
}

impl Reader {
    fn open(path: &Path, looping: bool) -> Result<Self> {
        Ok(Self {
            path: path.to_owned(),
            looping,
            decoder: Decoder::open(path)?,
        })
    }

    /// The next block, in the memory of a used one. What cannot be read
    /// ends the recording.
    fn fill(&mut self, mut samples: Vec<f32>) -> Block {
        samples.clear();
        let mut fresh = false;
        let mut last = false;
        while samples.len() < BLOCK && !last {
            let before = samples.len();
            let more = self.decoder.read(BLOCK - before, &mut samples);
            if matches!(more, Ok(true)) {
                fresh = false;
                continue;
            }
            // From the beginning, unless there is nothing there either.
            let nothing = fresh && samples.len() == before;
            last = true;
            if self.looping && !nothing {
                if let Ok(decoder) = Decoder::open(&self.path) {
                    self.decoder = decoder;
                    (fresh, last) = (true, false);
                }
            }
        }
        Block { samples, last }
    }
}

enum Source {
    /// From a thread, and back to it.
    #[cfg_attr(not(feature = "output"), allow(dead_code))]
    Thread(Receiver<Block>, SyncSender<Vec<f32>>),
    /// Read in place, where nobody waits for the sound.
    Here(Box<Reader>),
}

pub(crate) enum Next {
    Sample(f32),
    /// Not read yet.
    Later,
    End,
}

/// The samples of one playing of a recording, one after another.
pub(crate) struct Feed {
    source: Source,
    block: Block,
    at: usize,
}

impl Feed {
    /// Read by a thread of its own: for a device.
    #[cfg_attr(not(feature = "output"), allow(dead_code))]
    pub fn thread(path: &Path, looping: bool) -> Result<Self> {
        let (sender, blocks) = sync_channel(AHEAD);
        let (back, used) = sync_channel::<Vec<f32>>(AHEAD + 2);
        let path = path.to_owned();
        std::thread::Builder::new()
            .name("axiom-sound".into())
            .spawn(move || {
                let Ok(mut reader) = Reader::open(&path, looping) else {
                    return;
                };
                loop {
                    let block = reader.fill(used.try_recv().unwrap_or_default());
                    let last = block.last;
                    // Nobody listens any more.
                    if sender.send(block).is_err() || last {
                        break;
                    }
                }
            })
            .map_err(|error| Error(error.to_string()))?;
        Ok(Self::new(Source::Thread(blocks, back)))
    }

    /// Read when it is asked for: a mixer without a device.
    pub fn here(path: &Path, looping: bool) -> Result<Self> {
        let reader = Reader::open(path, looping)?;
        Ok(Self::new(Source::Here(Box::new(reader))))
    }

    fn new(source: Source) -> Self {
        Self {
            source,
            block: Block::default(),
            at: 0,
        }
    }

    pub fn next(&mut self) -> Next {
        loop {
            if let Some(sample) = self.block.samples.get(self.at) {
                self.at += 1;
                return Next::Sample(*sample);
            }
            if self.block.last {
                return Next::End;
            }
            self.at = 0;
            match &mut self.source {
                Source::Thread(blocks, back) => match blocks.try_recv() {
                    Ok(block) => {
                        let used = std::mem::replace(&mut self.block, block);
                        if used.samples.capacity() > 0 {
                            let _ = back.try_send(used.samples);
                        }
                    }
                    Err(TryRecvError::Empty) => {
                        self.at = self.block.samples.len();
                        return Next::Later;
                    }
                    Err(TryRecvError::Disconnected) => return Next::End,
                },
                Source::Here(reader) => {
                    self.block = reader.fill(std::mem::take(&mut self.block.samples));
                }
            }
        }
    }
}

/// A recording that plays: the two samples the voice is between.
pub(crate) struct Stream {
    /// Never locked: only its owner asks for sounds.
    feed: Mutex<Feed>,
    pair: [f32; 2],
    filled: usize,
    /// The second one is the last there is.
    closing: bool,
}

impl Stream {
    pub fn new(feed: Feed) -> Self {
        Self {
            feed: Mutex::new(feed),
            pair: [0.0; 2],
            filled: 0,
            closing: false,
        }
    }

    /// The sound at `cursor`, which counts from the first of the pair, and
    /// on by `step`. Silence, without going on, while the file is behind;
    /// None at the end.
    pub fn sound(&mut self, cursor: &mut f64, step: f64) -> Option<f32> {
        let feed = self.feed.get_mut().unwrap_or_else(PoisonError::into_inner);
        loop {
            while self.filled < 2 {
                match feed.next() {
                    Next::Sample(sample) => {
                        self.pair[self.filled] = sample;
                        self.filled += 1;
                    }
                    Next::Later => return Some(0.0),
                    Next::End if self.filled == 0 => return None,
                    Next::End => {
                        self.pair[1] = self.pair[0];
                        self.filled = 2;
                        self.closing = true;
                    }
                }
            }
            if *cursor < 1.0 {
                break;
            }
            if self.closing {
                return None;
            }
            *cursor -= 1.0;
            self.pair[0] = self.pair[1];
            self.filled = 1;
        }
        let fraction = *cursor as f32;
        *cursor += step;
        Some(self.pair[0] * (1.0 - fraction) + self.pair[1] * fraction)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Clip, Command, Mixer, Source};

    /// Twelve seconds of steps, a file that is long enough to be read
    /// while it plays.
    fn recording(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("axiom-{name}-{}.wav", std::process::id()));
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 8000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(&path, spec).unwrap();
        for at in 0..96_001i32 {
            writer.write_sample((at % 30_000) as i16).unwrap();
        }
        writer.finalize().unwrap();
        path
    }

    fn heard(clip: Clip, looping: bool, pitch: f32, frames: usize) -> (Vec<f32>, usize) {
        let mut mixer = Mixer::new(8000).unwrap();
        mixer.apply(Command::Master(1.0)).unwrap();
        mixer.add_clip(clip).unwrap();
        let source = Source {
            looping,
            pitch,
            ..Default::default()
        };
        let play = Command::Play {
            slot: 3,
            clip: 0,
            source,
        };
        mixer.apply(play).unwrap();
        let heard = (0..frames).map(|_| mixer.next_frame()[0]).collect();
        (heard, mixer.active_voices())
    }

    #[test]
    fn a_recording_sounds_as_if_it_were_in_memory() {
        let path = recording("same");
        let long = Clip::load(&path).unwrap();
        assert!(long.is_stream() && long.samples().is_empty());
        assert!((long.seconds() - 12.0).abs() < 0.001);
        let whole = Clip::from_wav(&std::fs::read(&path).unwrap()).unwrap();
        for (looping, pitch) in [(false, 1.0), (true, 1.0), (false, 1.5), (true, 0.7)] {
            let a = heard(long.clone(), looping, pitch, 150_000);
            let b = heard(whole.clone(), looping, pitch, 150_000);
            let apart = a.0.iter().zip(&b.0).map(|(a, b)| (a - b).abs());
            let apart = apart.fold(0.0, f32::max);
            assert!(apart < 0.01, "{looping} {pitch}: {apart}");
            assert_eq!(a.1, b.1);
        }
        std::fs::remove_file(path).unwrap();
    }

    /// A thread that is behind makes a pause, and nothing is lost.
    #[test]
    fn a_thread_reads_ahead_and_ends_with_its_listener() {
        let path = recording("thread");
        let mut stream = Stream::new(Feed::thread(&path, false).unwrap());
        let (mut cursor, mut sum, mut silent) = (0.0, 0.0f64, 0);
        while let Some(sample) = stream.sound(&mut cursor, 1.0) {
            if stream.filled < 2 {
                silent += 1;
                std::thread::sleep(std::time::Duration::from_millis(1));
                continue;
            }
            sum += f64::from(sample);
        }
        let whole = Clip::from_wav(&std::fs::read(&path).unwrap()).unwrap();
        let wanted: f64 = whole.samples().iter().map(|s| f64::from(*s)).sum();
        assert!((sum - wanted).abs() < 0.01, "{sum} {wanted}, {silent}");
        // Dropped in the middle, the thread goes too.
        let feed = Feed::thread(&path, true).unwrap();
        let super::Source::Thread(blocks, back) = feed.source else {
            unreachable!()
        };
        assert!(!blocks.recv().unwrap().last);
        drop(blocks);
        let start = std::time::Instant::now();
        while back.send(Vec::new()).is_ok() {
            assert!(start.elapsed().as_secs() < 10);
            std::thread::yield_now();
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_recording_that_is_gone_ends_at_once() {
        let path = recording("gone");
        let clip = Clip::load(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let mut mixer = Mixer::new(8000).unwrap();
        mixer.add_clip(clip).unwrap();
        let play = Command::Play {
            slot: 0,
            clip: 0,
            source: Source::default(),
        };
        assert!(mixer.apply(play).is_err());
        let feed = Feed::thread(&path, true).unwrap();
        mixer.apply_fed(play, Some(feed)).unwrap();
        for _ in 0..1000 {
            assert_eq!(mixer.next_frame(), [0.0; 2]);
            std::thread::sleep(std::time::Duration::from_millis(1));
            if mixer.active_voices() == 0 {
                break;
            }
        }
        assert_eq!(mixer.active_voices(), 0);
        assert!(Clip::load(&path).is_err());
    }
}
