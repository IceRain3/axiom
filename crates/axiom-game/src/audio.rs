//! Native game-to-audio binding. No device or renderer is required.
use crate::Game;
use axiom_audio::{Command, Listener, Mixer, Source, MAX_VOICES};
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

/// Owns a prepared mixer and exclusive voice bindings for one Game instance.
/// Call sync after simulation updates; render PCM independently at the audio
/// sample rate. The game itself never calls into an audio device.
pub struct GameAudio {
    mixer: Mixer,
    emitters: Vec<Emitter>,
    cues: Vec<Cue>,
    active: [bool; MAX_VOICES],
    cursor: usize,
    epoch: u64,
}

impl GameAudio {
    /// Mixer must have no active voices. All clips are registered by the host
    /// before construction. Cue names refer to script events, not OS inputs.
    pub fn new(mixer: Mixer, game: &Game, emitters: Vec<Emitter>, cues: Vec<Cue>) -> Result<Self> {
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
            let position = game
                .node_position(emitter.node)
                .ok_or_else(|| Error("missing emitter node".into()))?;
            emitter.source(position).validate()?;
        }
        for cue in &cues {
            reserve(&mut used, cue.slot, cue.clip, mixer.clip_count())?;
            if cue.rule.trim().is_empty() || cue.rule.chars().count() > 64 {
                return Err(Error("invalid audio cue rule".into()));
            }
            cue.source().validate()?;
        }
        Ok(Self {
            mixer,
            emitters,
            cues,
            active: [false; MAX_VOICES],
            cursor: game.events().len(),
            epoch: game.reset_epoch(),
        })
    }

    pub fn mixer(&self) -> &Mixer {
        &self.mixer
    }

    pub fn render(&mut self, frames: &mut [[f32; 2]]) {
        self.mixer.render(frames);
    }

    /// Updates the player-relative listener, follows live emitter positions,
    /// stops removed emitters and plays newly observed named rule events.
    /// No allocations on the valid path. Validate every spatial value before
    /// applying commands. Repeated sync at the same tick does not replay cues.
    pub fn sync(&mut self, game: &Game) -> Result<SyncReport> {
        let reset = self.epoch != game.reset_epoch();
        let cursor = if reset { 0 } else { self.cursor };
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
        if reset {
            for slot in 0..MAX_VOICES {
                self.mixer.apply(Command::Stop { slot })?;
            }
        }
        self.mixer.apply(Command::Listener(listener))?;
        for command in pending.into_iter().flatten() {
            self.mixer.apply(command)?;
        }
        self.active = active;
        self.cursor = game.events().len();
        self.epoch = game.reset_epoch();
        Ok(report)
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
        let scene = Scene::from_json(include_bytes!("../../../assets/scenes/gate.json")).unwrap();
        let rules: Rules =
            serde_json::from_str(include_str!("../../../assets/games/gate.json")).unwrap();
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
