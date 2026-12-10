//! Bounded mono-clip/stereo-output mixer, independent of graphics and devices.
#![forbid(unsafe_code)]

mod clip;
mod commands;
#[cfg(feature = "output")]
pub mod output;

pub use clip::{Clip, CLIP_EXTENSIONS};
pub use commands::AudioPlugin;

use axiom_core::{Error, Result};
use axiom_scene::Scene;
use glam::Vec3;
use serde::{Deserialize, Serialize};

pub const MAX_VOICES: usize = 32;
pub const MAX_CLIPS: usize = 32;
pub const MAX_BATCH_COMMANDS: usize = 2 * MAX_VOICES + 1;
/// About six minutes of 44.1 kHz mono across all clips of one mixer.
const MAX_TOTAL_SAMPLES: usize = 16_000_000;

fn valid_position(value: [f32; 3]) -> bool {
    value.iter().all(|v| v.is_finite() && v.abs() <= 1e6)
}

fn valid_rate(rate: u32) -> bool {
    (8000..=192000).contains(&rate)
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Listener {
    pub position: [f32; 3],
    /// World-space direction toward the listener's right ear.
    pub right: [f32; 3],
}

impl Default for Listener {
    fn default() -> Self {
        Self {
            position: [0.0; 3],
            right: [1.0, 0.0, 0.0],
        }
    }
}

impl Listener {
    pub fn validate(&self) -> Result<()> {
        let right = Vec3::from_array(self.right);
        if !valid_position(self.position)
            || !valid_position(self.right)
            || right.length_squared() < 1e-6
        {
            return Err(Error("invalid audio listener".into()));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    /// None is nonspatial, centered sound.
    pub position: Option<[f32; 3]>,
    pub gain: f32,
    pub range: f32,
    pub looping: bool,
    /// Playback speed and pitch, 0.1..3 (1 is the original).
    #[serde(default = "unit_pitch")]
    pub pitch: f32,
}

fn unit_pitch() -> f32 {
    1.0
}

impl Default for Source {
    fn default() -> Self {
        Self {
            position: None,
            gain: 1.0,
            range: 10.0,
            looping: false,
            pitch: 1.0,
        }
    }
}

impl Source {
    pub fn validate(&self) -> Result<()> {
        if self.position.is_some_and(|p| !valid_position(p))
            || !(0.0..=1.0).contains(&self.gain)
            || !(0.1..=1000.0).contains(&self.range)
            || !(0.1..=3.0).contains(&self.pitch)
        {
            return Err(Error("invalid audio source".into()));
        }
        Ok(())
    }

    /// Resolve a source's world position at a host-controlled scene boundary.
    /// Hosts must call again when an attached node moves.
    pub fn at_node(mut self, scene: &Scene, node: u32) -> Result<Self> {
        self.position = Some(scene.world_matrix(node)?.w_axis.truncate().to_array());
        self.validate()?;
        Ok(self)
    }

    fn stereo_gains(self, listener: Listener) -> [f32; 2] {
        let (pan, attenuation) = if let Some(position) = self.position {
            let delta = Vec3::from_array(position) - Vec3::from_array(listener.position);
            let distance = delta.length();
            let pan = if distance > 1e-6 {
                (delta / distance)
                    .dot(Vec3::from_array(listener.right).normalize())
                    .clamp(-1.0, 1.0)
            } else {
                0.0
            };
            (pan, (1.0 - distance / self.range).max(0.0))
        } else {
            (0.0, 1.0)
        };
        let gain = self.gain * attenuation;
        [
            gain * ((1.0 - pan) * 0.5).sqrt(),
            gain * ((1.0 + pan) * 0.5).sqrt(),
        ]
    }
}

#[derive(Clone, Copy)]
struct Voice {
    clip: usize,
    cursor: f64,
    source: Source,
    gains: [f32; 2],
}

/// Commands contain no file paths, allocations or device handles.
#[derive(Debug, Clone, Copy)]
pub enum Command {
    Play {
        slot: usize,
        clip: usize,
        source: Source,
    },
    Stop {
        slot: usize,
    },
    Source {
        slot: usize,
        source: Source,
    },
    Listener(Listener),
    Master(f32),
}

/// Fixed-capacity command packet. One queue entry can carry a complete game
/// audio update, including stop-all, listener update and new voices on reset.
#[derive(Debug, Clone)]
pub struct CommandBatch {
    commands: [Command; MAX_BATCH_COMMANDS],
    len: usize,
}

impl Default for CommandBatch {
    fn default() -> Self {
        Self {
            commands: [Command::Stop { slot: 0 }; MAX_BATCH_COMMANDS],
            len: 0,
        }
    }
}

impl CommandBatch {
    pub fn push(&mut self, command: Command) -> Result<()> {
        let target = self
            .commands
            .get_mut(self.len)
            .ok_or_else(|| Error("audio command batch limit reached".into()))?;
        *target = command;
        self.len += 1;
        Ok(())
    }

    pub fn as_slice(&self) -> &[Command] {
        &self.commands[..self.len]
    }
}

pub struct Mixer {
    rate: u32,
    clips: Vec<Clip>,
    voices: [Option<Voice>; MAX_VOICES],
    samples: usize,
    listener: Listener,
    master: f32,
}

impl Default for Mixer {
    fn default() -> Self {
        Self {
            rate: 48000,
            clips: Vec::new(),
            voices: [None; MAX_VOICES],
            samples: 0,
            listener: Listener::default(),
            master: 0.3,
        }
    }
}

impl Mixer {
    pub fn new(rate: u32) -> Result<Self> {
        let mut mixer = Self::default();
        mixer.set_sample_rate(rate)?;
        Ok(mixer)
    }

    pub fn set_sample_rate(&mut self, rate: u32) -> Result<()> {
        if !valid_rate(rate) {
            return Err(Error("invalid audio sample rate".into()));
        }
        self.rate = rate;
        Ok(())
    }

    pub fn sample_rate(&self) -> u32 {
        self.rate
    }

    pub fn master(&self) -> f32 {
        self.master
    }

    pub fn listener(&self) -> Listener {
        self.listener
    }

    pub fn clip_count(&self) -> usize {
        self.clips.len()
    }

    pub fn active_voices(&self) -> usize {
        self.voices.iter().flatten().count()
    }

    /// Host-only registration before moving the mixer into a device callback.
    pub fn add_clip(&mut self, clip: Clip) -> Result<usize> {
        if self.clips.len() >= MAX_CLIPS || clip.samples.len() > MAX_TOTAL_SAMPLES - self.samples {
            return Err(Error("audio clip cache limit reached".into()));
        }
        let id = self.clips.len();
        self.samples += clip.samples.len();
        self.clips.push(clip);
        Ok(id)
    }

    pub fn apply(&mut self, command: Command) -> Result<()> {
        match command {
            Command::Master(gain) => {
                if !(0.0..=1.0).contains(&gain) {
                    return Err(Error("invalid master gain".into()));
                }
                self.master = gain;
            }
            Command::Listener(listener) => {
                listener.validate()?;
                self.listener = listener;
                for voice in self.voices.iter_mut().flatten() {
                    voice.gains = voice.source.stereo_gains(listener);
                }
            }
            Command::Play { slot, clip, source } => {
                source.validate()?;
                if slot >= MAX_VOICES || clip >= self.clips.len() {
                    return Err(Error("unknown audio slot or clip".into()));
                }
                self.voices[slot] = Some(Voice {
                    clip,
                    cursor: 0.0,
                    source,
                    gains: source.stereo_gains(self.listener),
                });
            }
            Command::Stop { slot } => {
                let voice = self
                    .voices
                    .get_mut(slot)
                    .ok_or_else(|| Error("unknown audio slot".into()))?;
                *voice = None;
            }
            Command::Source { slot, source } => {
                source.validate()?;
                let voice = self
                    .voices
                    .get_mut(slot)
                    .and_then(Option::as_mut)
                    .ok_or_else(|| Error("inactive audio slot".into()))?;
                voice.source = source;
                voice.gains = source.stereo_gains(self.listener);
            }
        }
        Ok(())
    }

    /// No allocations, locks, I/O or clip decoding in the sample loop.
    pub fn next_frame(&mut self) -> [f32; 2] {
        let mut mixed = [0.0; 2];
        for slot in &mut self.voices {
            let Some(voice) = slot else { continue };
            let clip = &self.clips[voice.clip];
            let length = clip.samples.len();
            let index = voice.cursor as usize;
            let fraction = (voice.cursor - index as f64) as f32;
            let next = if index + 1 < length {
                index + 1
            } else if voice.source.looping {
                0
            } else {
                index
            };
            let sample = clip.samples[index] * (1.0 - fraction) + clip.samples[next] * fraction;
            mixed[0] += sample * voice.gains[0];
            mixed[1] += sample * voice.gains[1];
            voice.cursor +=
                f64::from(clip.rate) / f64::from(self.rate) * f64::from(voice.source.pitch);
            if voice.cursor >= length as f64 {
                if voice.source.looping {
                    voice.cursor %= length as f64;
                } else {
                    *slot = None;
                }
            }
        }
        mixed.map(|sample| (sample * self.master).clamp(-1.0, 1.0))
    }

    pub fn render(&mut self, frames: &mut [[f32; 2]]) {
        for frame in frames {
            *frame = self.next_frame();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_scene::{Document, Node, Transform};

    fn test_mixer() -> Mixer {
        let mut mixer = Mixer::new(48000).unwrap();
        mixer
            .add_clip(Clip::new(24000, vec![1.0, 0.0]).unwrap())
            .unwrap();
        mixer.apply(Command::Master(1.0)).unwrap();
        mixer
    }

    #[test]
    fn bounded_command_batch_preserves_order() {
        let mut batch = CommandBatch::default();
        for index in 0..MAX_BATCH_COMMANDS {
            batch.push(Command::Stop { slot: index }).unwrap();
        }
        assert!(batch.push(Command::Master(0.5)).is_err());
        assert_eq!(batch.as_slice().len(), MAX_BATCH_COMMANDS);
        for (index, command) in batch.as_slice().iter().enumerate() {
            assert!(matches!(command, Command::Stop { slot } if *slot == index));
        }
    }

    #[test]
    fn resampling_and_one_shot_finish() {
        let mut mixer = test_mixer();
        mixer
            .apply(Command::Play {
                slot: 0,
                clip: 0,
                source: Source::default(),
            })
            .unwrap();
        let mut frames = [[0.0; 2]; 5];
        mixer.render(&mut frames);
        assert!((frames[0][0] - 0.5f32.sqrt()).abs() < 1e-6);
        assert!((frames[1][0] - frames[0][0] * 0.5).abs() < 1e-6);
        assert_eq!(frames[2], [0.0; 2]);
        assert_eq!(frames[4], [0.0; 2]);
        assert_eq!(mixer.active_voices(), 0);
    }

    #[test]
    fn stereo_pan_distance_and_listener_change() {
        let mut mixer = test_mixer();
        let source = Source {
            position: Some([-2.0, 0.0, 0.0]),
            looping: true,
            ..Default::default()
        };
        mixer
            .apply(Command::Play {
                slot: 0,
                clip: 0,
                source,
            })
            .unwrap();
        let left = mixer.next_frame();
        assert!((left[0] - 0.8).abs() < 1e-6 && left[1] == 0.0);
        mixer
            .apply(Command::Listener(Listener {
                right: [-1.0, 0.0, 0.0],
                ..Default::default()
            }))
            .unwrap();
        let right = mixer.next_frame();
        assert!(right[0] == 0.0 && right[1] > 0.0);
        mixer
            .apply(Command::Source {
                slot: 0,
                source: Source {
                    position: Some([20.0, 0.0, 0.0]),
                    ..source
                },
            })
            .unwrap();
        assert_eq!(mixer.next_frame(), [0.0; 2]);
    }

    #[test]
    fn loops_clips_and_rejects_invalid_updates() {
        let mut mixer = test_mixer();
        let source = Source {
            looping: true,
            ..Default::default()
        };
        for slot in 0..MAX_VOICES {
            mixer
                .apply(Command::Play {
                    slot,
                    clip: 0,
                    source,
                })
                .unwrap();
        }
        assert_eq!(mixer.next_frame(), [1.0; 2]);
        assert!(mixer.apply(Command::Master(f32::NAN)).is_err());
        assert_eq!(mixer.master(), 1.0);
        assert!(mixer
            .apply(Command::Play {
                slot: MAX_VOICES,
                clip: 0,
                source
            })
            .is_err());
        assert!(mixer
            .apply(Command::Play {
                slot: 0,
                clip: 99,
                source
            })
            .is_err());
        for _ in 0..20 {
            mixer.next_frame();
        }
        assert_eq!(mixer.active_voices(), MAX_VOICES);
        for slot in 0..MAX_VOICES {
            mixer.apply(Command::Stop { slot }).unwrap();
        }
        assert_eq!(mixer.next_frame(), [0.0; 2]);
    }

    #[test]
    fn source_resolves_parented_scene_position() {
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![
                Node {
                    id: 1,
                    name: "Group".into(),
                    parent: None,
                    transform: Transform {
                        translation: [2.0, 1.0, 0.0],
                        ..Default::default()
                    },
                    asset: None,
                },
                Node {
                    id: 2,
                    name: "Emitter".into(),
                    parent: Some(1),
                    transform: Transform {
                        translation: [3.0, 0.0, 0.0],
                        ..Default::default()
                    },
                    asset: None,
                },
            ],
        })
        .unwrap();
        assert_eq!(
            Source::default().at_node(&scene, 2).unwrap().position,
            Some([5.0, 1.0, 0.0])
        );
        assert!(Source::default().at_node(&scene, 9).is_err());
    }
}
