//! Native game-to-audio binding. No device or renderer is required.
mod definition;
mod scene;
pub use definition::{AudioDefinition, ClipDefinition};
#[cfg(feature = "device-audio")]
pub use scene::DeviceSceneAudio;
pub use scene::{camera_listener, SceneAudio, SceneListener, SceneSource, SceneZone, SCENE_MASTER};

use crate::Game;
use axiom_audio::{Command, CommandBatch, Listener, Mixer, Source, MAX_VOICES};
use axiom_core::{Error, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Emitter {
    pub slot: usize,
    pub clip: usize,
    pub node: u32,
    pub gain: f32,
    pub range: f32,
}

impl Emitter {
    fn source(self, position: [f32; 3]) -> Source {
        Source {
            position: Some(position),
            gain: self.gain,
            range: self.range,
            looping: true,
            pitch: 1.0,
            effects: Default::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cue {
    pub slot: usize,
    pub clip: usize,
    pub rule: String,
    pub gain: f32,
}

impl Cue {
    fn source(&self) -> Source {
        Source {
            gain: self.gain,
            ..Default::default()
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SyncReport {
    pub tick: u64,
    pub reset: bool,
    pub started_emitters: usize,
    pub stopped_emitters: usize,
    pub played_cues: usize,
}

struct Bindings {
    emitters: Vec<Emitter>,
    cues: Vec<Cue>,
    active: [bool; MAX_VOICES],
    cursor: usize,
    epoch: u64,
}

struct Prepared {
    batch: CommandBatch,
    active: [bool; MAX_VOICES],
    cursor: usize,
    epoch: u64,
    report: SyncReport,
}

impl Bindings {
    fn new(mixer: &Mixer, game: &Game, emitters: Vec<Emitter>, cues: Vec<Cue>) -> Result<Self> {
        if mixer.active_voices() != 0
            || emitters.len() > MAX_VOICES
            || cues.len() > MAX_VOICES
            || emitters.len() + cues.len() > MAX_VOICES
        {
            return Err(Error("invalid game audio voice budget".into()));
        }
        let mut used = [false; MAX_VOICES];
        for emitter in &emitters {
            reserve(&mut used, emitter.slot, emitter.clip, mixer.clip_count())?;
            if game.entity_for_node(emitter.node).is_none() {
                return Err(Error("missing emitter node".into()));
            }
            emitter
                .source(game.node_position(emitter.node).unwrap_or([0.0; 3]))
                .validate()?;
        }
        for cue in &cues {
            reserve(&mut used, cue.slot, cue.clip, mixer.clip_count())?;
            if cue.rule.trim().is_empty() || cue.rule.chars().count() > 64 {
                return Err(Error("invalid audio cue rule".into()));
            }
            cue.source().validate()?;
        }
        Ok(Self {
            emitters,
            cues,
            active: [false; MAX_VOICES],
            cursor: game.events().len(),
            epoch: game.reset_epoch(),
        })
    }

    /// Prepare without consuming events or changing binding state. A failed
    /// device enqueue can retry this update on the next host boundary.
    fn prepare(&self, game: &Game) -> Result<Prepared> {
        let reset = self.epoch != game.reset_epoch();
        let cursor = if reset {
            game.event_baseline()
        } else {
            self.cursor
        };
        let events = game
            .events()
            .get(cursor..)
            .ok_or_else(|| Error("game audio requires the original game instance".into()))?;
        let listener = Listener {
            position: game.player_position(),
            ..Default::default()
        };
        listener.validate()?;

        let mut report = SyncReport {
            tick: game.world().tick(),
            reset,
            ..Default::default()
        };
        let mut pending = [None; MAX_VOICES];
        let mut active = if reset {
            [false; MAX_VOICES]
        } else {
            self.active
        };
        for emitter in &self.emitters {
            let slot = emitter.slot;
            if let Some(position) = game.node_position(emitter.node) {
                let source = emitter.source(position);
                source.validate()?;
                pending[slot] = Some(if active[slot] {
                    Command::Source { slot, source }
                } else {
                    active[slot] = true;
                    report.started_emitters += 1;
                    Command::Play {
                        slot,
                        clip: emitter.clip,
                        source,
                    }
                });
            } else if active[slot] {
                active[slot] = false;
                report.stopped_emitters += 1;
                pending[slot] = Some(Command::Stop { slot });
            }
        }
        for cue in &self.cues {
            if events.iter().any(|event| event.rule == cue.rule) {
                report.played_cues += 1;
                pending[cue.slot] = Some(Command::Play {
                    slot: cue.slot,
                    clip: cue.clip,
                    source: cue.source(),
                });
            }
        }
        // All commands refer to exclusive, prevalidated slots and clips.
        // Looping voices cannot finish between syncs.
        let mut batch = CommandBatch::default();
        if reset {
            for slot in 0..MAX_VOICES {
                batch.push(Command::Stop { slot })?;
            }
        }
        batch.push(Command::Listener(listener))?;
        for command in pending.into_iter().flatten() {
            batch.push(command)?;
        }
        Ok(Prepared {
            batch,
            active,
            cursor: game.events().len(),
            epoch: game.reset_epoch(),
            report,
        })
    }

    fn commit(&mut self, prepared: Prepared) -> SyncReport {
        self.active = prepared.active;
        self.cursor = prepared.cursor;
        self.epoch = prepared.epoch;
        prepared.report
    }
}

/// Owns a prepared mixer and exclusive voice bindings for one Game instance.
/// Call sync after simulation updates; render PCM independently.
pub struct GameAudio {
    mixer: Mixer,
    bindings: Bindings,
}

impl GameAudio {
    /// Mixer must have no active voices and all clips must be registered.
    pub fn new(mixer: Mixer, game: &Game, emitters: Vec<Emitter>, cues: Vec<Cue>) -> Result<Self> {
        let bindings = Bindings::new(&mixer, game, emitters, cues)?;
        Ok(Self { mixer, bindings })
    }

    pub fn mixer(&self) -> &Mixer {
        &self.mixer
    }

    pub fn render(&mut self, frames: &mut [[f32; 2]]) {
        self.mixer.render(frames);
    }

    /// Same validated binding state and commands as the device adapter.
    pub fn sync(&mut self, game: &Game) -> Result<SyncReport> {
        let prepared = self.bindings.prepare(game)?;
        for &command in prepared.batch.as_slice() {
            self.mixer.apply(command)?;
        }
        Ok(self.bindings.commit(prepared))
    }
}

/// Real device playback for the same native Game bindings. The output
/// callback owns the only mixer; the host never renders a second copy.
#[cfg(feature = "device-audio")]
pub struct DeviceGameAudio {
    output: axiom_audio::output::Output,
    bindings: Bindings,
}

#[cfg(feature = "device-audio")]
impl DeviceGameAudio {
    pub fn new(mixer: Mixer, game: &Game, emitters: Vec<Emitter>, cues: Vec<Cue>) -> Result<Self> {
        let bindings = Bindings::new(&mixer, game, emitters, cues)?;
        let output = axiom_audio::output::Output::open(mixer)?;
        Ok(Self { output, bindings })
    }

    /// On queue failure no binding progress is committed. A later sync can
    /// retry pending cues and use current emitter/listener positions.
    pub fn sync(&mut self, game: &Game) -> Result<SyncReport> {
        self.try_sync(game)?
            .ok_or_else(|| Error("audio command queue full".into()))
    }

    /// None means the device queue was full; retry at the next host boundary.
    pub fn try_sync(&mut self, game: &Game) -> Result<Option<SyncReport>> {
        self.check_device()?;
        let prepared = self.bindings.prepare(game)?;
        if !self.output.try_send_batch(&prepared.batch)? {
            return Ok(None);
        }
        Ok(Some(self.bindings.commit(prepared)))
    }

    pub fn check_device(&self) -> Result<()> {
        if self.output.failed() || self.output.rejected_commands() != 0 {
            return Err(Error(
                "game audio device failed or rejected commands".into(),
            ));
        }
        Ok(())
    }

    pub fn sample_rate(&self) -> u32 {
        self.output.sample_rate
    }

    pub fn channels(&self) -> u16 {
        self.output.channels
    }

    pub fn failed(&self) -> bool {
        self.output.failed()
    }

    pub fn rejected_commands(&self) -> u32 {
        self.output.rejected_commands()
    }
}

fn reserve(used: &mut [bool; MAX_VOICES], slot: usize, clip: usize, clips: usize) -> Result<()> {
    if slot >= MAX_VOICES || clip >= clips || used[slot] {
        return Err(Error("invalid or duplicate game audio slot or clip".into()));
    }
    used[slot] = true;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Input, Rules};
    use axiom_audio::Clip;
    use axiom_scene::Scene;

    fn game() -> Game {
        let scene = Scene::from_json(include_bytes!("../../../testdata/scenes/gate.json")).unwrap();
        let rules: Rules =
            serde_json::from_str(include_str!("../../../testdata/games/gate.json")).unwrap();
        Game::new(&scene, &rules).unwrap()
    }

    fn mixer() -> Mixer {
        let mut mixer = Mixer::new(48000).unwrap();
        mixer
            .add_clip(Clip::new(48000, vec![0.5; 800]).unwrap())
            .unwrap();
        mixer
    }

    fn emitter() -> Emitter {
        Emitter {
            slot: 0,
            clip: 0,
            node: 8,
            gain: 0.5,
            range: 10.0,
        }
    }

    fn cue() -> Cue {
        Cue {
            slot: 1,
            clip: 0,
            rule: "key_collected".into(),
            gain: 0.5,
        }
    }

    #[test]
    fn failed_enqueue_can_retry_without_losing_cues() {
        let mut game = game();
        let mut bindings = Bindings::new(&mixer(), &game, vec![emitter()], vec![cue()]).unwrap();
        let initial = bindings.prepare(&game).unwrap();
        bindings.commit(initial);
        for _ in 0..13 {
            game.step(Input {
                right: true,
                ..Default::default()
            })
            .unwrap();
        }
        let rejected = bindings.prepare(&game).unwrap();
        assert_eq!(rejected.report.played_cues, 1);
        assert_eq!(rejected.report.stopped_emitters, 1);
        // No commit: model an output queue that rejected the entire packet.
        let retry = bindings.prepare(&game).unwrap();
        assert_eq!(retry.report, rejected.report);
        bindings.commit(retry);
        assert_eq!(bindings.prepare(&game).unwrap().report.played_cues, 0);
        game.reset().unwrap();
        let reset = bindings.prepare(&game).unwrap();
        assert!(reset.report.reset);
        assert_eq!(reset.report.started_emitters, 1);
        assert_eq!(reset.batch.as_slice().len(), MAX_VOICES + 2);
    }

    #[test]
    fn follows_listener_stops_removed_emitter_and_plays_event_once() {
        let mut game = game();
        let mut audio = GameAudio::new(mixer(), &game, vec![emitter()], vec![cue()]).unwrap();
        assert_eq!(audio.sync(&game).unwrap().started_emitters, 1);
        let mut frames = [[0.0; 2]; 800];
        audio.render(&mut frames);
        assert!(frames[0][1] > frames[0][0]);
        for _ in 0..13 {
            game.step(Input {
                right: true,
                ..Default::default()
            })
            .unwrap();
        }
        let report = audio.sync(&game).unwrap();
        assert_eq!(report.tick, 13);
        assert_eq!(report.stopped_emitters, 1);
        assert_eq!(report.played_cues, 1);
        assert_eq!(audio.mixer().listener().position, game.player_position());
        assert_eq!(game.node_position(8), None);
        assert_eq!(audio.sync(&game).unwrap().played_cues, 0);
        audio.render(&mut frames);
        assert!(frames[0][0] > 0.0);
        assert_eq!(frames[0][0], frames[0][1]);
        assert_eq!(audio.mixer().active_voices(), 0);
    }

    #[test]
    fn reset_restarts_emitters_and_rearms_event_cues() {
        let mut game = game();
        let mut audio = GameAudio::new(mixer(), &game, vec![emitter()], vec![cue()]).unwrap();
        audio.sync(&game).unwrap();
        for _ in 0..13 {
            game.step(Input {
                right: true,
                ..Default::default()
            })
            .unwrap();
        }
        assert_eq!(audio.sync(&game).unwrap().played_cues, 1);
        game.reset().unwrap();
        let reset = audio.sync(&game).unwrap();
        assert!(reset.reset);
        assert_eq!(reset.started_emitters, 1);
        assert_eq!(audio.mixer().active_voices(), 1);
        assert_eq!(game.reset_epoch(), 1);
        for _ in 0..13 {
            game.step(Input {
                right: true,
                ..Default::default()
            })
            .unwrap();
        }
        assert_eq!(audio.sync(&game).unwrap().played_cues, 1);
    }

    #[test]
    fn validates_bindings_and_tracks_live_body_positions() {
        let mut game = game();
        assert!(GameAudio::new(
            mixer(),
            &game,
            vec![emitter()],
            vec![Cue { slot: 0, ..cue() }]
        )
        .is_err());
        assert!(GameAudio::new(
            mixer(),
            &game,
            vec![Emitter {
                node: 999,
                ..emitter()
            }],
            vec![]
        )
        .is_err());
        assert!(GameAudio::new(
            mixer(),
            &game,
            vec![Emitter {
                clip: 99,
                ..emitter()
            }],
            vec![]
        )
        .is_err());
        assert!(GameAudio::new(
            mixer(),
            &game,
            vec![],
            vec![Cue {
                gain: f32::NAN,
                ..cue()
            }]
        )
        .is_err());
        let initial = game.node_position(1).unwrap();
        game.step(Input {
            right: true,
            ..Default::default()
        })
        .unwrap();
        assert_ne!(game.node_position(1).unwrap(), initial);
        assert_eq!(game.node_position(1), Some(game.player_position()));
    }
}
