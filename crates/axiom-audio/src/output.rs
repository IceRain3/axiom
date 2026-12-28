//! Optional CPAL device adapter. The callback owns its mixer; hosts send
//! bounded, nonblocking commands. No file reads or decoding in the callback:
//! long recordings come from threads of their own.
use crate::stream::{Feed, Stream};
use crate::{Clip, Command, CommandBatch, Mixer, MAX_VOICES};
use axiom_core::{Error, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};

const QUEUE_CAPACITY: usize = 64;
/// Mixers on their way: scenes change one at a time.
const MIXERS: usize = 4;

#[derive(Default)]
struct Status {
    failed: AtomicBool,
    rejected: AtomicU32,
}

/// Commands, and what the recordings among them are read from, by the place
/// of the command.
struct Packet {
    /// Which mixer they are for.
    mixer: u32,
    batch: CommandBatch,
    feeds: Vec<(usize, Option<Feed>)>,
}

/// What the callback has used: it is freed by the host.
enum Spent {
    Packet(#[allow(dead_code)] Packet),
    Stream(#[allow(dead_code)] Stream),
    Mixer(#[allow(dead_code)] Box<Mixer>),
    Clip(#[allow(dead_code)] Clip),
}

pub struct Output {
    _stream: cpal::Stream,
    commands: SyncSender<Packet>,
    /// The files of long recordings by their numbers.
    files: Mutex<Vec<Option<Arc<PathBuf>>>>,
    clips: SyncSender<(u32, Clip)>,
    mixers: SyncSender<Box<Mixer>>,
    /// The number of the mixer things are sent to.
    mixer: u32,
    spent: Mutex<Receiver<Spent>>,
    status: Arc<Status>,
    pub sample_rate: u32,
    pub channels: u16,
}

impl Output {
    pub fn open(mut mixer: Mixer) -> Result<Self> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or_else(|| Error("no default audio output device".into()))?;
        let supported = device
            .default_output_config()
            .map_err(|e| Error(e.to_string()))?;
        let config = supported.config();
        if !(1..=8).contains(&config.channels) {
            return Err(Error("unsupported output channel count".into()));
        }
        mixer.set_sample_rate(config.sample_rate.0)?;
        mixer.reserve_clips();
        let (commands, receiver) = sync_channel(QUEUE_CAPACITY);
        let (clips, more) = sync_channel(QUEUE_CAPACITY);
        let (mixers, next) = sync_channel(MIXERS);
        // There is room for all there can be.
        let (back, spent) = sync_channel(2 * QUEUE_CAPACITY + 1 + 2 * MAX_VOICES + MIXERS);
        let file = |clip: &Clip| clip.file.as_ref().map(|(path, _)| path.clone());
        let files = Mutex::new(mixer.clips.iter().map(file).collect());
        let status = Arc::new(Status::default());
        let desk = Desk {
            mixer: Box::new(mixer),
            number: 0,
            mixers: next,
            packets: receiver,
            clips: more,
            back,
            status: status.clone(),
        };
        let stream = match supported.sample_format() {
            SampleFormat::F32 => build::<f32>(&device, &config, desk, status.clone()),
            SampleFormat::I16 => build::<i16>(&device, &config, desk, status.clone()),
            SampleFormat::U16 => build::<u16>(&device, &config, desk, status.clone()),
            format => {
                return Err(Error(format!(
                    "unsupported output sample format: {format:?}"
                )))
            }
        }?;
        stream.play().map_err(|e| Error(e.to_string()))?;
        Ok(Self {
            _stream: stream,
            commands,
            clips,
            mixers,
            mixer: 0,
            files,
            spent: Mutex::new(spent),
            status,
            sample_rate: config.sample_rate.0,
            channels: config.channels,
        })
    }

    /// Go on with another mixer on the open device: opening one takes a tenth
    /// of a second. What was sent to the one before and not played yet is
    /// dropped with it.
    pub fn replace(&mut self, mut mixer: Mixer) -> Result<()> {
        mixer.set_sample_rate(self.sample_rate)?;
        mixer.reserve_clips();
        let file = |clip: &Clip| clip.file.as_ref().map(|(path, _)| path.clone());
        let files = mixer.clips.iter().map(file).collect();
        self.mixers
            .try_send(Box::new(mixer))
            .map_err(|_| Error("the audio device does not answer".into()))?;
        self.mixer = self.mixer.wrapping_add(1);
        *self.files.lock().unwrap_or_else(|held| held.into_inner()) = files;
        Ok(())
    }

    /// Success means enqueued, not yet applied. A full or disconnected queue
    /// returns immediately; invalid commands are counted by the consumer.
    pub fn send(&self, command: Command) -> Result<()> {
        let mut batch = CommandBatch::default();
        batch.push(command)?;
        self.send_batch(&batch)
    }

    /// Enqueue a complete ordered packet or none of it. The device applies
    /// individual commands in order before producing PCM; invalid commands
    /// are counted, not rolled back. Enqueue success is not playback proof.
    pub fn send_batch(&self, batch: &CommandBatch) -> Result<()> {
        if !self.try_send_batch(batch)? {
            return Err(Error("audio command queue full".into()));
        }
        Ok(())
    }

    /// False means temporary backpressure, not a failed device. No packet
    /// was enqueued. A disconnected consumer is an error.
    pub fn try_send_batch(&self, batch: &CommandBatch) -> Result<bool> {
        if batch.as_slice().is_empty() {
            return Ok(true);
        }
        if let Ok(spent) = self.spent.lock() {
            spent.try_iter().for_each(drop);
        }
        let mut feeds = Vec::new();
        let files = self.files.lock().unwrap_or_else(|held| held.into_inner());
        for (at, command) in batch.as_slice().iter().enumerate() {
            if let Command::Play { clip, source, .. } = command {
                if let Some(Some(path)) = files.get(*clip) {
                    feeds.push((at, Some(Feed::thread(path, source.looping)?)));
                }
            }
        }
        let packet = Packet {
            mixer: self.mixer,
            batch: batch.clone(),
            feeds,
        };
        match self.commands.try_send(packet) {
            Ok(()) => Ok(true),
            Err(TrySendError::Full(_)) => Ok(false),
            Err(TrySendError::Disconnected(_)) => {
                Err(Error("audio command queue disconnected".into()))
            }
        }
    }

    /// Give the mixer another clip; its number is the next one. False: try
    /// again later.
    pub fn try_add_clip(&self, clip: Clip) -> Result<bool> {
        let file = clip.file.as_ref().map(|(path, _)| path.clone());
        match self.clips.try_send((self.mixer, clip)) {
            Ok(()) => {
                let mut files = self.files.lock().unwrap_or_else(|held| held.into_inner());
                files.push(file);
                Ok(true)
            }
            Err(TrySendError::Full(_)) => Ok(false),
            Err(TrySendError::Disconnected(_)) => {
                Err(Error("audio command queue disconnected".into()))
            }
        }
    }

    pub fn failed(&self) -> bool {
        self.status.failed.load(Ordering::Relaxed)
    }

    pub fn rejected_commands(&self) -> u32 {
        self.status.rejected.load(Ordering::Relaxed)
    }
}

/// What the callback has: the mixer and what hosts send it.
struct Desk {
    mixer: Box<Mixer>,
    number: u32,
    mixers: Receiver<Box<Mixer>>,
    packets: Receiver<Packet>,
    clips: Receiver<(u32, Clip)>,
    back: SyncSender<Spent>,
    status: Arc<Status>,
}

impl Desk {
    /// Take in what was sent. Nothing is freed here.
    fn take_in(&mut self) {
        while let Ok(mixer) = self.mixers.try_recv() {
            let old = std::mem::replace(&mut self.mixer, mixer);
            self.number = self.number.wrapping_add(1);
            let _ = self.back.try_send(Spent::Mixer(old));
        }
        let reject = || {
            self.status.rejected.fetch_add(1, Ordering::Relaxed);
        };
        // Before the commands that play them.
        while let Ok((mixer, clip)) = self.clips.try_recv() {
            if mixer != self.number {
                let _ = self.back.try_send(Spent::Clip(clip));
            } else if self.mixer.add_clip(clip).is_err() {
                reject();
            }
        }
        let mut processed = 0;
        while processed < QUEUE_CAPACITY {
            let Ok(mut packet) = self.packets.try_recv() else {
                break;
            };
            processed += packet.batch.as_slice().len();
            let own = packet.mixer == self.number;
            for (at, &command) in packet.batch.as_slice().iter().enumerate() {
                if !own {
                    break;
                }
                let feed = packet.feeds.iter_mut().find(|(of, _)| *of == at);
                let feed = feed.and_then(|(_, feed)| feed.take());
                if self.mixer.apply_fed(command, feed).is_err() {
                    reject();
                }
            }
            let _ = self.back.try_send(Spent::Packet(packet));
        }
        for stream in self.mixer.ended.drain(..) {
            let _ = self.back.try_send(Spent::Stream(stream));
        }
    }
}

fn build<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    mut desk: Desk,
    errors: Arc<Status>,
) -> Result<cpal::Stream> {
    let channels = usize::from(config.channels);
    device
        .build_output_stream(
            config,
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
                desk.take_in();
                for frame in data.chunks_mut(channels) {
                    let [left, right] = desk.mixer.next_frame();
                    if channels == 1 {
                        frame[0] = T::from_sample((left + right) * 0.5);
                    } else {
                        for (index, sample) in frame.iter_mut().enumerate() {
                            *sample = T::from_sample(match index {
                                0 => left,
                                1 => right,
                                _ => 0.0,
                            });
                        }
                    }
                }
            },
            move |_| {
                errors.failed.store(true, Ordering::Relaxed);
            },
            None,
        )
        .map_err(|e| Error(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_mixer_takes_over_and_hears_nothing_of_the_old_one() {
        let (mixers, next) = sync_channel(MIXERS);
        let (commands, packets) = sync_channel(QUEUE_CAPACITY);
        let (more, clips) = sync_channel(QUEUE_CAPACITY);
        let (back, spent) = sync_channel(QUEUE_CAPACITY);
        let status = Arc::new(Status::default());
        let mut desk = Desk {
            mixer: Box::new(Mixer::default()),
            number: 0,
            mixers: next,
            packets,
            clips,
            back,
            status: status.clone(),
        };
        let clip = || Clip::new(48000, vec![0.5; 480]).unwrap();
        let louder = |mixer: u32| {
            let mut batch = CommandBatch::default();
            batch.push(Command::Master(0.25)).unwrap();
            let feeds = Vec::new();
            Packet {
                mixer,
                batch,
                feeds,
            }
        };
        let usual = Mixer::default().master;
        more.send((0, clip())).unwrap();
        commands.send(louder(0)).unwrap();
        desk.take_in();
        assert_eq!((desk.mixer.clips.len(), desk.mixer.master), (1, 0.25));
        // Sent to the old one, and it has not looked yet.
        more.send((0, clip())).unwrap();
        commands.send(louder(0)).unwrap();
        mixers.send(Box::new(Mixer::default())).unwrap();
        more.send((1, clip())).unwrap();
        desk.take_in();
        assert_eq!((desk.mixer.clips.len(), desk.mixer.master), (1, usual));
        assert_eq!(status.rejected.load(Ordering::Relaxed), 0);
        // The host frees all of it.
        let kinds = |spent: Vec<Spent>| spent.len();
        assert_eq!(kinds(spent.try_iter().collect()), 4);
        commands.send(louder(1)).unwrap();
        desk.take_in();
        assert_eq!(desk.mixer.master, 0.25);
    }
}
