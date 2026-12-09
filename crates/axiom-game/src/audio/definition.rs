//! Explicit host-selected audio content. No file I/O in game or device ticks.
use super::{Bindings, Cue, Emitter, GameAudio};
use crate::Game;
use axiom_audio::{Clip, Command, Mixer, MAX_CLIPS};
use axiom_core::{Error, Result};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::{Component, Path};

const MAX_BYTES: u64 = 128 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ClipDefinition {
    Wav { path: String },
    Tone { hz: f32, seconds: f32 },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioDefinition {
    pub version: u32,
    pub master: f32,
    pub clips: Vec<ClipDefinition>,
    pub emitters: Vec<Emitter>,
    pub cues: Vec<Cue>,
}

impl AudioDefinition {
    pub fn load(path: &Path) -> Result<Self> {
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .map_err(|error| Error(error.to_string()))?
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| Error(error.to_string()))?;
        Self::from_json(&bytes)
    }

    pub fn from_json(bytes: &[u8]) -> Result<Self> {
        if bytes.len() as u64 > MAX_BYTES {
            return Err(Error("audio definition exceeds byte limit".into()));
        }
        let definition: Self =
            serde_json::from_slice(bytes).map_err(|error| Error(error.to_string()))?;
        definition.validate()?;
        Ok(definition)
    }

    pub fn validate(&self) -> Result<()> {
        if self.version != 1
            || !(0.0..=1.0).contains(&self.master)
            || self.clips.len() > MAX_CLIPS
            || self.emitters.len() > axiom_audio::MAX_VOICES
            || self.cues.len() > axiom_audio::MAX_VOICES
            || self.emitters.len() + self.cues.len() > axiom_audio::MAX_VOICES
        {
            return Err(Error("invalid audio definition or budget".into()));
        }
        for clip in &self.clips {
            match clip {
                ClipDefinition::Wav { path } => {
                    if path.is_empty()
                        || path.len() > 256
                        || path.contains(['\\', ':', '\0'])
                        || Path::new(path)
                            .components()
                            .any(|part| !matches!(part, Component::Normal(_)))
                    {
                        return Err(Error("audio clip path must be relative to the root".into()));
                    }
                }
                ClipDefinition::Tone { hz, seconds } => {
                    if !(20.0..=2000.0).contains(hz) || !(0.02..=10.0).contains(seconds) {
                        return Err(Error("invalid audio tone definition".into()));
                    }
                }
            }
        }
        Ok(())
    }

    /// Decode clips and verify bindings against the same authoritative game.
    pub fn prepare(&self, root: &Path, game: &Game) -> Result<Mixer> {
        self.validate()?;
        let root = root
            .canonicalize()
            .map_err(|error| Error(error.to_string()))?;
        let mut mixer = Mixer::default();
        mixer.apply(Command::Master(self.master))?;
        for clip in &self.clips {
            let decoded = match clip {
                ClipDefinition::Wav { path } => {
                    let path = root
                        .join(path)
                        .canonicalize()
                        .map_err(|error| Error(error.to_string()))?;
                    if !path.starts_with(&root) || !path.is_file() {
                        return Err(Error("audio clip is outside the root or not a file".into()));
                    }
                    Clip::load_wav(&path)?
                }
                ClipDefinition::Tone { hz, seconds } => Clip::tone(48000, *hz, *seconds)?,
            };
            mixer.add_clip(decoded)?;
        }
        Bindings::new(&mixer, game, self.emitters.clone(), self.cues.clone())?;
        Ok(mixer)
    }

    pub fn headless(&self, root: &Path, game: &Game) -> Result<GameAudio> {
        GameAudio::new(
            self.prepare(root, game)?,
            game,
            self.emitters.clone(),
            self.cues.clone(),
        )
    }

    #[cfg(feature = "device-audio")]
    pub fn open_device(&self, root: &Path, game: &Game) -> Result<super::DeviceGameAudio> {
        super::DeviceGameAudio::new(
            self.prepare(root, game)?,
            game,
            self.emitters.clone(),
            self.cues.clone(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Input, Rules};
    use axiom_scene::Scene;

    #[test]
    fn bundled_audio_definition_drives_native_pcm_and_rejects_bad_paths() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let scene = Scene::load(&root.join("scenes/gate.json")).unwrap();
        let rules = Rules::load(&root.join("games/gate.json")).unwrap();
        let mut game = Game::new(&scene, &rules).unwrap();
        let mut definition = AudioDefinition::load(&root.join("audio/gate.json")).unwrap();
        let mut audio = definition.headless(&root, &game).unwrap();
        assert_eq!(audio.sync(&game).unwrap().started_emitters, 1);
        let mut frames = [[0.0; 2]; 800];
        audio.render(&mut frames);
        assert!(frames.iter().flatten().any(|sample| sample.abs() > 0.001));
        for _ in 0..13 {
            game.step(Input {
                right: true,
                ..Default::default()
            })
            .unwrap();
        }
        let report = audio.sync(&game).unwrap();
        assert_eq!(report.played_cues, 1);
        assert_eq!(report.stopped_emitters, 1);
        definition.clips[0] = ClipDefinition::Wav {
            path: "../outside.wav".into(),
        };
        assert!(definition.prepare(&root, &game).is_err());
    }
}
