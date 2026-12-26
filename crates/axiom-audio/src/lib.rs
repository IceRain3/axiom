//! Bounded mono-clip/stereo-output mixer, independent of graphics and devices.
#![forbid(unsafe_code)]

mod clip;
mod commands;
mod decode;
mod effects;
#[cfg(feature = "output")]
pub mod output;
mod stream;

pub use clip::{Clip, CLIP_EXTENSIONS};
pub use commands::AudioPlugin;
pub use effects::{Chorus, Distortion, Echo, Effects, HighPass, LowPass, Reverb, MAX_ECHO_MS};

use axiom_core::{Error, Result};
use axiom_scene::Scene;
use glam::Vec3;
use serde::{Deserialize, Serialize};
use stream::{Feed, Stream};

/// Most sounds at once: mixing more would take the time of a device callback.
pub const MAX_VOICES: usize = 256;
pub const MAX_CLIPS: usize = 1024;
/// Sources that can play through filters at once (others play dry).
pub const EFFECT_SLOTS: usize = 8;
/// Samples in memory across all clips of one mixer: 256 MiB, about 25 minutes
/// at 44.1 kHz. Long recordings are not among them.
const MAX_TOTAL_SAMPLES: usize = 64_000_000;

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
    /// Filters on this source (Unity's audio filter components).
    #[serde(default, skip_serializing_if = "Effects::is_empty")]
    pub effects: Effects,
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
            effects: Effects::default(),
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
        self.effects.validate()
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
    /// Effect slot whose filter state this voice uses.
    chain: Option<usize>,
}

/// Preallocated filter state: slots for filtered sources and the two
/// channels of the listener's filters.
struct EffectBank {
    chains: Vec<effects::Chain>,
    owners: [Option<usize>; EFFECT_SLOTS],
    master: Vec<effects::Chain>,
}

impl EffectBank {
    fn new(rate: u32) -> Self {
        Self {
            chains: (0..EFFECT_SLOTS)
                .map(|_| effects::Chain::new(rate, 0))
                .collect(),
            owners: [None; EFFECT_SLOTS],
            // The right channel's reverb lines are a little longer (stereo).
            master: vec![effects::Chain::new(rate, 0), effects::Chain::new(rate, 23)],
        }
    }

    /// A free slot for `slot`'s voice, reset and configured.
    fn claim(&mut self, slot: usize, settings: &Effects) -> Option<usize> {
        self.release(slot);
        let free = self.owners.iter().position(Option::is_none)?;
        self.owners[free] = Some(slot);
        let chain = &mut self.chains[free];
        chain.configure(settings);
        chain.reset();
        Some(free)
    }

    fn release(&mut self, slot: usize) {
        for owner in &mut self.owners {
            if *owner == Some(slot) {
                *owner = None;
            }
        }
    }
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
    /// Filters on the listener: applied to the whole mix.
    ListenerEffects(Effects),
}

/// A command packet. One queue entry can carry a complete game audio update,
/// including stop-all, listener update and new voices on reset. A device
/// gives it back after use: its callback frees nothing.
#[derive(Debug, Clone, Default)]
pub struct CommandBatch {
    commands: Vec<Command>,
}

impl CommandBatch {
    pub fn push(&mut self, command: Command) -> Result<()> {
        // A stop and a start of every voice, and what is said of the whole.
        if self.commands.len() >= 2 * MAX_VOICES + 4 {
            return Err(Error(format!(
                "one update of the sound has at most {} commands",
                2 * MAX_VOICES + 4
            )));
        }
        self.commands.push(command);
        Ok(())
    }

    pub fn as_slice(&self) -> &[Command] {
        &self.commands
    }
}

pub struct Mixer {
    rate: u32,
    clips: Vec<Clip>,
    voices: [Option<Voice>; MAX_VOICES],
    /// The voices from here on have never been used.
    used: usize,
    samples: usize,
    listener: Listener,
    master: f32,
    /// Long recordings that play, by voice.
    streams: Vec<Option<Stream>>,
    /// Those that do not any more: a device callback gives them away.
    ended: Vec<Stream>,
    /// Filter state, when enabled with [`Mixer::enable_effects`].
    effects: Option<EffectBank>,
    listener_effects: Effects,
}

impl Default for Mixer {
    fn default() -> Self {
        Self {
            rate: 48000,
            clips: Vec::new(),
            voices: [None; MAX_VOICES],
            used: 0,
            samples: 0,
            listener: Listener::default(),
            master: 0.3,
            streams: (0..MAX_VOICES).map(|_| None).collect(),
            ended: Vec::with_capacity(2 * MAX_VOICES),
            effects: None,
            listener_effects: Effects::default(),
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
        if self.effects.is_some() {
            self.enable_effects();
        }
        Ok(())
    }

    /// Allocate the filter state (host-side, before the mixer moves into a
    /// device callback). Without it filters are ignored.
    pub fn enable_effects(&mut self) {
        let mut bank = EffectBank::new(self.rate);
        for chain in &mut bank.master {
            chain.configure(&self.listener_effects);
        }
        for voice in self.voices.iter_mut().flatten() {
            voice.chain = None;
        }
        self.effects = Some(bank);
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

    /// Registration. In a device callback it allocates nothing after
    /// [`Mixer::reserve_clips`].
    pub fn add_clip(&mut self, clip: Clip) -> Result<usize> {
        if self.clips.len() >= MAX_CLIPS {
            return Err(Error(format!("a scene has at most {MAX_CLIPS} sounds")));
        }
        if clip.samples.len() > MAX_TOTAL_SAMPLES - self.samples {
            return Err(Error(format!(
                "the short sounds of a scene take at most {} MiB together, {} are taken: use fewer or shorter ones",
                (MAX_TOTAL_SAMPLES * 4) >> 20,
                (self.samples * 4) >> 20
            )));
        }
        let id = self.clips.len();
        self.samples += clip.samples.len();
        self.clips.push(clip);
        Ok(id)
    }

    /// Room for all the clips there can be, before the mixer moves into a
    /// device callback.
    pub fn reserve_clips(&mut self) {
        self.clips.reserve_exact(MAX_CLIPS - self.clips.len());
    }

    pub fn apply(&mut self, command: Command) -> Result<()> {
        // Nobody waits for the sound here: read the file in place.
        let feed = self
            .stream_of(&command)
            .map(|(path, looping)| Feed::here(path, looping))
            .transpose()?;
        let result = self.apply_fed(command, feed);
        self.ended.clear();
        result
    }

    /// The file a command plays, when it is a long recording.
    fn stream_of(&self, command: &Command) -> Option<(&std::path::Path, bool)> {
        let Command::Play { clip, source, .. } = command else {
            return None;
        };
        let (path, _) = self.clips.get(*clip)?.file.as_ref()?;
        Some((path, source.looping))
    }

    /// End the recording of a voice.
    fn silence(&mut self, slot: usize) {
        if let Some(stream) = self.streams[slot].take() {
            self.ended.push(stream);
        }
    }

    /// Apply a command; a long recording comes with what it is read from.
    pub(crate) fn apply_fed(&mut self, command: Command, feed: Option<Feed>) -> Result<()> {
        match command {
            Command::Master(gain) => {
                if !(0.0..=1.0).contains(&gain) {
                    return Err(Error("invalid master gain".into()));
                }
                self.master = gain;
            }
            Command::ListenerEffects(effects) => {
                effects.validate()?;
                self.listener_effects = effects;
                if let Some(bank) = &mut self.effects {
                    for chain in &mut bank.master {
                        chain.configure(&effects);
                    }
                }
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
                let chain = match &mut self.effects {
                    Some(bank) if !source.effects.is_empty() => bank.claim(slot, &source.effects),
                    Some(bank) => {
                        bank.release(slot);
                        None
                    }
                    None => None,
                };
                self.silence(slot);
                if self.clips[clip].is_stream() {
                    let feed = feed.ok_or_else(|| Error("a recording cannot be read".into()))?;
                    self.streams[slot] = Some(Stream::new(feed));
                }
                self.used = self.used.max(slot + 1);
                self.voices[slot] = Some(Voice {
                    clip,
                    cursor: 0.0,
                    source,
                    gains: source.stereo_gains(self.listener),
                    chain,
                });
            }
            Command::Stop { slot } => {
                let voice = self
                    .voices
                    .get_mut(slot)
                    .ok_or_else(|| Error("unknown audio slot".into()))?;
                *voice = None;
                self.silence(slot);
                if let Some(bank) = &mut self.effects {
                    bank.release(slot);
                }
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
                if let Some(bank) = &mut self.effects {
                    match voice.chain {
                        _ if source.effects.is_empty() => {
                            bank.release(slot);
                            voice.chain = None;
                        }
                        Some(chain) => bank.chains[chain].configure(&source.effects),
                        None => voice.chain = bank.claim(slot, &source.effects),
                    }
                }
            }
        }
        Ok(())
    }

    /// No allocations, locks, I/O or clip decoding in the sample loop.
    pub fn next_frame(&mut self) -> [f32; 2] {
        let mut mixed = [0.0; 2];
        for (index, slot) in self.voices[..self.used].iter_mut().enumerate() {
            let Some(voice) = slot else { continue };
            let clip = &self.clips[voice.clip];
            let step = f64::from(clip.rate) / f64::from(self.rate) * f64::from(voice.source.pitch);
            if let Some(stream) = &mut self.streams[index] {
                match stream.sound(&mut voice.cursor, step) {
                    Some(mut sample) => {
                        if let (Some(chain), Some(bank)) = (voice.chain, &mut self.effects) {
                            sample = bank.chains[chain].process(sample);
                        }
                        mixed[0] += sample * voice.gains[0];
                        mixed[1] += sample * voice.gains[1];
                    }
                    None => {
                        *slot = None;
                        self.ended.extend(self.streams[index].take());
                        if let Some(bank) = &mut self.effects {
                            bank.release(index);
                        }
                    }
                }
                continue;
            }
            let length = clip.samples.len();
            let cursor_index = voice.cursor as usize;
            let fraction = (voice.cursor - cursor_index as f64) as f32;
            let next = if cursor_index + 1 < length {
                cursor_index + 1
            } else if voice.source.looping {
                0
            } else {
                // The end of the clip: no other sample to go to.
                cursor_index
            };
            let mut sample =
                clip.samples[cursor_index] * (1.0 - fraction) + clip.samples[next] * fraction;
            if let (Some(chain), Some(bank)) = (voice.chain, &mut self.effects) {
                sample = bank.chains[chain].process(sample);
            }
            mixed[0] += sample * voice.gains[0];
            mixed[1] += sample * voice.gains[1];
            voice.cursor += step;
            if voice.cursor >= length as f64 {
                if voice.source.looping {
                    voice.cursor %= length as f64;
                } else {
                    *slot = None;
                    if let Some(bank) = &mut self.effects {
                        bank.release(index);
                    }
                }
            }
        }
        if let Some(bank) = &mut self.effects {
            if !self.listener_effects.is_empty() {
                mixed[0] = bank.master[0].process(mixed[0]);
                mixed[1] = bank.master[1].process(mixed[1]);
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
    fn filters_run_per_source_and_on_the_listener() {
        let rate = 48000;
        let mut mixer = Mixer::new(rate).unwrap();
        mixer.enable_effects();
        let tone = Clip::tone(rate, 2000.0, 1.0).unwrap();
        mixer.add_clip(tone).unwrap();
        mixer.apply(Command::Master(1.0)).unwrap();
        let muffled = Source {
            effects: Effects {
                low_pass: Some(LowPass {
                    cutoff: 300.0,
                    resonance: 1.0,
                }),
                ..Effects::default()
            },
            ..Source::default()
        };
        let peak = |mixer: &mut Mixer| {
            let mut frames = vec![[0.0; 2]; 4800];
            mixer.render(&mut frames);
            frames
                .iter()
                .skip(2400)
                .map(|f| f[0].abs())
                .fold(0.0, f32::max)
        };
        mixer
            .apply(Command::Play {
                slot: 0,
                clip: 0,
                source: Source::default(),
            })
            .unwrap();
        let dry = peak(&mut mixer);
        mixer
            .apply(Command::Play {
                slot: 0,
                clip: 0,
                source: muffled,
            })
            .unwrap();
        let filtered = peak(&mut mixer);
        assert!(filtered < dry * 0.1, "{filtered} vs {dry}");
        // The same filter on the listener muffles every source.
        mixer
            .apply(Command::Play {
                slot: 0,
                clip: 0,
                source: Source::default(),
            })
            .unwrap();
        mixer
            .apply(Command::ListenerEffects(muffled.effects))
            .unwrap();
        assert!(peak(&mut mixer) < dry * 0.1);
        // Without the filter state, filters are ignored.
        let mut plain = Mixer::new(rate).unwrap();
        plain
            .add_clip(Clip::tone(rate, 2000.0, 1.0).unwrap())
            .unwrap();
        plain.apply(Command::Master(1.0)).unwrap();
        plain
            .apply(Command::Play {
                slot: 0,
                clip: 0,
                source: muffled,
            })
            .unwrap();
        assert!(peak(&mut plain) > dry * 0.9);
        // Only EFFECT_SLOTS voices are filtered; the rest play dry.
        mixer
            .apply(Command::ListenerEffects(Effects::default()))
            .unwrap();
        for slot in 0..=EFFECT_SLOTS {
            mixer
                .apply(Command::Play {
                    slot,
                    clip: 0,
                    source: muffled,
                })
                .unwrap();
        }
        let filtered_voices = mixer
            .voices
            .iter()
            .flatten()
            .filter(|voice| voice.chain.is_some())
            .count();
        assert_eq!(filtered_voices, EFFECT_SLOTS);
        mixer.apply(Command::Stop { slot: 0 }).unwrap();
        mixer
            .apply(Command::Source {
                slot: EFFECT_SLOTS,
                source: muffled,
            })
            .unwrap();
        assert!(
            mixer.voices[EFFECT_SLOTS].unwrap().chain.is_some(),
            "a freed slot is reused"
        );
    }

    #[test]
    fn bounded_command_batch_preserves_order() {
        let mut batch = CommandBatch::default();
        let most = 2 * MAX_VOICES + 4;
        for index in 0..most {
            batch.push(Command::Stop { slot: index }).unwrap();
        }
        assert!(batch.push(Command::Master(0.5)).is_err());
        assert_eq!(batch.as_slice().len(), most);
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

    /// The last sample of a clip has none after it, whatever voice plays it.
    #[test]
    fn a_short_clip_ends_in_any_voice() {
        let mut mixer = test_mixer();
        let play = Command::Play {
            slot: MAX_VOICES - 1,
            clip: 0,
            source: Source::default(),
        };
        mixer.apply(play).unwrap();
        let heard: Vec<f32> = (0..5).map(|_| mixer.next_frame()[0]).collect();
        assert!(heard[0] > 0.0 && heard[1] == heard[0] * 0.5);
        assert_eq!(heard[2..], [0.0; 3]);
        assert_eq!(mixer.active_voices(), 0);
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
