//! Optional CPAL device adapter. The callback owns its mixer; hosts send
//! bounded, nonblocking commands. No file reads or decoding in the callback.
use crate::{Clip, Command, CommandBatch, Mixer};
use axiom_core::{Error, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};

const QUEUE_CAPACITY: usize = 64;

#[derive(Default)]
struct Status {
    failed: AtomicBool,
    rejected: AtomicU32,
}

pub struct Output {
    _stream: cpal::Stream,
    commands: SyncSender<CommandBatch>,
    clips: SyncSender<Clip>,
    /// Used batches, to be freed here and not in the callback.
    spent: Mutex<Receiver<CommandBatch>>,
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
        // One more than can wait: there is room for each.
        let (back, spent) = sync_channel(QUEUE_CAPACITY + 1);
        let receiver = (receiver, more, back);
        let status = Arc::new(Status::default());
        let stream = match supported.sample_format() {
            SampleFormat::F32 => build::<f32>(&device, &config, mixer, receiver, status.clone()),
            SampleFormat::I16 => build::<i16>(&device, &config, mixer, receiver, status.clone()),
            SampleFormat::U16 => build::<u16>(&device, &config, mixer, receiver, status.clone()),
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
            spent: Mutex::new(spent),
            status,
            sample_rate: config.sample_rate.0,
            channels: config.channels,
        })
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
        match self.commands.try_send(batch.clone()) {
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
        match self.clips.try_send(clip) {
            Ok(()) => Ok(true),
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

fn build<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    mut mixer: Mixer,
    (receiver, clips, back): (
        Receiver<CommandBatch>,
        Receiver<Clip>,
        SyncSender<CommandBatch>,
    ),
    status: Arc<Status>,
) -> Result<cpal::Stream> {
    let channels = usize::from(config.channels);
    let errors = status.clone();
    device
        .build_output_stream(
            config,
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
                // Before the commands that play them.
                while let Ok(clip) = clips.try_recv() {
                    if mixer.add_clip(clip).is_err() {
                        status.rejected.fetch_add(1, Ordering::Relaxed);
                    }
                }
                let mut processed = 0;
                while processed < QUEUE_CAPACITY {
                    let Ok(batch) = receiver.try_recv() else {
                        break;
                    };
                    processed += batch.as_slice().len();
                    for &command in batch.as_slice() {
                        if mixer.apply(command).is_err() {
                            status.rejected.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    let _ = back.try_send(batch);
                }
                for frame in data.chunks_mut(channels) {
                    let [left, right] = mixer.next_frame();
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
