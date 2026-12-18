//! Audio Source components of a scene bound to one Game: play on start,
//! script requests (`ctx.play_sound` / `ctx.stop_sound`), 3D positions that
//! follow moving objects, and the listener. Produces bounded mixer command
//! batches; hosts send them to a device or a headless mixer. No decoding,
//! file access or allocation-heavy work happens per frame.
use crate::behaviors::SoundRequest;
use crate::Game;
use axiom_audio::{
    Clip, Command, CommandBatch, Effects, Listener, Mixer, Reverb, Source, MAX_VOICES,
};
use axiom_core::{Error, Result};

/// One Audio Source: its object, decoded clip and settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SceneSource {
    pub node: u32,
    /// Mixer clip index; None when the source has no clip.
    pub clip: Option<usize>,
    pub volume: f32,
    pub pitch: f32,
    pub looping: bool,
    pub play_on_start: bool,
    pub spatial: bool,
    pub range: f32,
    /// The object's audio filters.
    pub effects: Effects,
}

/// An Audio Reverb Zone: inside `min_distance` of its object the listener
/// hears the full reverb, fading out toward `max_distance`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SceneZone {
    pub node: u32,
    pub min_distance: f32,
    pub max_distance: f32,
    pub reverb: Reverb,
}

/// The listener side of a scene: the object with the Audio Listener (else
/// the camera hosts pass in), its filters (applied to the whole mix) and
/// reverb zones.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SceneListener {
    pub node: Option<u32>,
    pub effects: Effects,
    pub zones: Vec<SceneZone>,
}

impl SceneListener {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The listener's filters plus the strongest reverb zone around
    /// `position` (when the listener has no reverb of its own).
    pub fn effects_at(&self, game: &Game, position: [f32; 3]) -> Effects {
        let mut effects = self.effects;
        if effects.reverb.is_some() {
            return effects;
        }
        let here = glam::Vec3::from_array(position);
        let mut best: Option<(f32, Reverb)> = None;
        for zone in &self.zones {
            let Some(center) = node_position(game, zone.node) else {
                continue;
            };
            let distance = here.distance(glam::Vec3::from_array(center));
            let weight = if distance <= zone.min_distance {
                1.0
            } else if distance >= zone.max_distance {
                0.0
            } else {
                1.0 - (distance - zone.min_distance) / (zone.max_distance - zone.min_distance)
            };
            if weight > 0.0 && best.is_none_or(|(strongest, _)| weight > strongest) {
                best = Some((weight, zone.reverb));
            }
        }
        if let Some((weight, mut reverb)) = best {
            reverb.room *= weight;
            effects.reverb = Some(reverb);
        }
        effects
    }
}

/// Master gain of scene audio (headroom for several voices).
pub const SCENE_MASTER: f32 = 0.8;

pub struct SceneAudio {
    /// The voice slot of a source is its index.
    sources: Vec<SceneSource>,
    /// Clip lengths in seconds, by mixer clip index.
    lengths: Vec<f64>,
    /// Per slot: the time (host clock, seconds) a one-shot ends, or
    /// infinity while looping; None when silent.
    playing: [Option<f64>; MAX_VOICES],
    epoch: Option<u64>,
    paused: bool,
    listener: SceneListener,
}

impl SceneAudio {
    /// A mixer with the clips registered and the scene bindings.
    pub fn prepare(clips: Vec<Clip>, sources: Vec<SceneSource>) -> Result<(Mixer, Self)> {
        let lengths = clips.iter().map(|clip| f64::from(clip.seconds())).collect();
        let scene = Self::new(lengths, sources)?;
        Ok((Self::mixer(clips)?, scene))
    }

    /// Bindings for a mixer prepared elsewhere (another thread or a
    /// device): `lengths` are the clip lengths in seconds by clip index.
    pub fn new(lengths: Vec<f64>, sources: Vec<SceneSource>) -> Result<Self> {
        if sources.len() > MAX_VOICES {
            return Err(Error(format!(
                "a scene can play at most {MAX_VOICES} audio sources"
            )));
        }
        for source in &sources {
            if source.clip.is_some_and(|clip| clip >= lengths.len()) {
                return Err(Error("audio source refers to an unknown clip".into()));
            }
            Self::source(source, None).validate()?;
        }
        Ok(Self {
            sources,
            lengths,
            playing: [None; MAX_VOICES],
            epoch: None,
            paused: false,
            listener: SceneListener::default(),
        })
    }

    /// The scene's Audio Listener object, listener filters and reverb zones.
    pub fn set_listener(&mut self, listener: SceneListener) -> Result<()> {
        listener.effects.validate()?;
        for zone in &listener.zones {
            Effects {
                reverb: Some(zone.reverb),
                ..Effects::default()
            }
            .validate()?;
            if !(zone.min_distance >= 0.0 && zone.max_distance > zone.min_distance) {
                return Err(Error("invalid reverb zone distances".into()));
            }
        }
        self.listener = listener;
        Ok(())
    }

    /// A mixer with `clips` registered at the scene master gain, with
    /// filter state allocated.
    pub fn mixer(clips: Vec<Clip>) -> Result<Mixer> {
        let mut mixer = Mixer::default();
        mixer.enable_effects();
        mixer.apply(Command::Master(SCENE_MASTER))?;
        for clip in clips {
            mixer.add_clip(clip)?;
        }
        Ok(mixer)
    }

    pub fn sources(&self) -> &[SceneSource] {
        &self.sources
    }

    fn source(source: &SceneSource, position: Option<[f32; 3]>) -> Source {
        Source {
            position: if source.spatial { position } else { None },
            gain: source.volume,
            range: source.range,
            looping: source.looping,
            pitch: source.pitch,
            effects: source.effects,
        }
    }

    /// Commands for this frame. `now` is a host clock in seconds;
    /// `listener` is the camera, used unless an object has the Audio
    /// Listener. Starts play-on-start sources when the game (re)starts,
    /// applies script requests and moves 3D sources.
    pub fn update(
        &mut self,
        game: &Game,
        listener: Listener,
        requests: &[SoundRequest],
        now: f64,
    ) -> Result<CommandBatch> {
        let listener = self
            .listener
            .node
            .and_then(|node| node_listener(game, node))
            .unwrap_or(listener);
        listener.validate()?;
        let mut batch = CommandBatch::default();
        let restart = self.epoch != Some(game.reset_epoch());
        let mut pending: [Option<Command>; MAX_VOICES] = [None; MAX_VOICES];
        if restart {
            self.epoch = Some(game.reset_epoch());
            for (slot, playing) in self.playing.iter_mut().enumerate() {
                if playing.take().is_some() {
                    pending[slot] = Some(Command::Stop { slot });
                }
            }
        }
        // One-shots that ended are silent in the mixer too.
        for playing in &mut self.playing {
            if playing.is_some_and(|end| end <= now) {
                *playing = None;
            }
        }
        if restart {
            for slot in 0..self.sources.len() {
                if self.sources[slot].play_on_start {
                    self.start(slot, game, now, &mut pending);
                }
            }
        }
        for request in requests {
            for slot in 0..self.sources.len() {
                if self.sources[slot].node != request.node {
                    continue;
                }
                if request.play {
                    self.start(slot, game, now, &mut pending);
                } else if self.playing[slot].take().is_some() || pending[slot].is_some() {
                    pending[slot] = Some(Command::Stop { slot });
                }
            }
        }
        batch.push(Command::Listener(listener))?;
        batch.push(Command::ListenerEffects(
            self.listener.effects_at(game, listener.position),
        ))?;
        batch.push(Command::Master(if self.paused {
            0.0
        } else {
            SCENE_MASTER
        }))?;
        for (slot, source) in self.sources.iter().enumerate() {
            if pending[slot].is_some() || !source.spatial || self.playing[slot].is_none() {
                continue;
            }
            // Keep a margin so a one-shot is never updated after it ended.
            if self.playing[slot].is_some_and(|end| end - now < 0.1) {
                continue;
            }
            if let Some(position) = node_position(game, source.node) {
                pending[slot] = Some(Command::Source {
                    slot,
                    source: Self::source(source, Some(position)),
                });
            }
        }
        for command in pending.into_iter().flatten() {
            batch.push(command)?;
        }
        Ok(batch)
    }

    fn start(
        &mut self,
        slot: usize,
        game: &Game,
        now: f64,
        pending: &mut [Option<Command>; MAX_VOICES],
    ) {
        let source = self.sources[slot];
        let Some(clip) = source.clip else {
            return;
        };
        let length = self.lengths[clip] / f64::from(source.pitch);
        self.playing[slot] = Some(if source.looping {
            f64::INFINITY
        } else {
            now + length
        });
        pending[slot] = Some(Command::Play {
            slot,
            clip,
            source: Self::source(&source, node_position(game, source.node)),
        });
    }

    /// Mute while the game is paused (voices keep their place).
    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    /// Commands that silence every playing voice.
    pub fn stop_all(&mut self) -> Result<CommandBatch> {
        let mut batch = CommandBatch::default();
        for (slot, playing) in self.playing.iter_mut().enumerate() {
            if playing.take().is_some() {
                batch.push(Command::Stop { slot })?;
            }
        }
        Ok(batch)
    }

    /// Sources playing now (by the host clock).
    pub fn playing(&self, now: f64) -> usize {
        self.playing
            .iter()
            .filter(|end| end.is_some_and(|end| end > now))
            .count()
    }
}

/// A listener at an object, its right ear along the object's +X.
fn node_listener(game: &Game, node: u32) -> Option<Listener> {
    let matrix = game.node_world(node)?;
    let right = matrix.x_axis.truncate().normalize_or_zero();
    Some(Listener {
        position: matrix.w_axis.truncate().to_array(),
        right: if right.length_squared() > 0.5 {
            right.to_array()
        } else {
            [1.0, 0.0, 0.0]
        },
    })
}

fn node_position(game: &Game, node: u32) -> Option<[f32; 3]> {
    game.node_world(node)
        .map(|matrix| matrix.w_axis.truncate().to_array())
        .or_else(|| game.node_position(node))
}

/// A listener at `eye` facing `target` with world up +Y.
pub fn camera_listener(eye: [f32; 3], target: [f32; 3]) -> Listener {
    let eye_v = glam::Vec3::from_array(eye);
    let forward = (glam::Vec3::from_array(target) - eye_v).normalize_or_zero();
    let right = forward.cross(glam::Vec3::Y);
    Listener {
        position: eye,
        right: if right.length_squared() > 1e-6 {
            right.normalize().to_array()
        } else {
            [1.0, 0.0, 0.0]
        },
    }
}

/// Scene audio played on the default output device. The stream owns the
/// mixer; commands are sent without blocking.
#[cfg(feature = "device-audio")]
pub struct DeviceSceneAudio {
    output: axiom_audio::output::Output,
    scene: SceneAudio,
    clock: std::time::Instant,
}

#[cfg(feature = "device-audio")]
impl DeviceSceneAudio {
    pub fn open(
        clips: Vec<Clip>,
        sources: Vec<SceneSource>,
        listener: SceneListener,
    ) -> Result<Self> {
        let (mixer, mut scene) = SceneAudio::prepare(clips, sources)?;
        scene.set_listener(listener)?;
        Ok(Self {
            output: axiom_audio::output::Output::open(mixer)?,
            scene,
            clock: std::time::Instant::now(),
        })
    }

    /// Send this frame's commands; a full queue drops the frame's updates
    /// (positions are re-sent next frame; play requests retry).
    pub fn update(&mut self, game: &Game, listener: Listener) -> Result<()> {
        let requests = game.drain_sound_requests();
        let now = self.clock.elapsed().as_secs_f64();
        let batch = self.scene.update(game, listener, &requests, now)?;
        self.output.try_send_batch(&batch)?;
        Ok(())
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.scene.set_paused(paused);
    }

    pub fn stop(&mut self) -> Result<()> {
        let batch = self.scene.stop_all()?;
        self.output.try_send_batch(&batch).map(|_| ())
    }

    pub fn playing(&self) -> usize {
        self.scene.playing(self.clock.elapsed().as_secs_f64())
    }

    pub fn failed(&self) -> bool {
        self.output.failed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Input, Rules};
    use axiom_scene::{Document, Node, Scene, Transform};

    fn game() -> Game {
        let node = |id: u32, x: f32| Node {
            id,
            name: format!("N{id}"),
            parent: None,
            transform: Transform {
                translation: [x, 0.0, 0.0],
                ..Transform::default()
            },
            asset: None,
        };
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![node(1, -3.0), node(2, 3.0)],
        })
        .unwrap();
        Game::new(&scene, &Rules::physics_only(Vec::new())).unwrap()
    }

    fn source(node: u32, looping: bool, play_on_start: bool) -> SceneSource {
        SceneSource {
            node,
            clip: Some(0),
            volume: 1.0,
            pitch: 1.0,
            looping,
            play_on_start,
            spatial: true,
            range: 20.0,
            effects: Effects::default(),
        }
    }

    #[test]
    fn the_listener_object_filters_and_reverb_zones_apply() {
        let game = game();
        let clip = Clip::tone(48000, 440.0, 0.5).unwrap();
        let (_, mut audio) = SceneAudio::prepare(vec![clip], vec![source(1, true, true)]).unwrap();
        let zone = SceneZone {
            node: 1,
            min_distance: 2.0,
            max_distance: 10.0,
            reverb: Reverb::default(),
        };
        audio
            .set_listener(SceneListener {
                node: Some(2),
                effects: Effects::default(),
                zones: vec![zone],
            })
            .unwrap();
        let camera = camera_listener([0.0, 0.0, 5.0], [0.0, 0.0, 0.0]);
        let batch = audio.update(&game, camera, &[], 0.0).unwrap();
        let mut heard = None;
        let mut effects = None;
        for command in batch.as_slice() {
            match command {
                Command::Listener(listener) => heard = Some(*listener),
                Command::ListenerEffects(value) => effects = Some(*value),
                _ => {}
            }
        }
        // Heard from object 2 at x = 3, six units from the zone at x = -3.
        assert_eq!(heard.unwrap().position, [3.0, 0.0, 0.0]);
        let reverb = effects.unwrap().reverb.unwrap();
        assert!((reverb.room - Reverb::default().room * 0.5).abs() < 1e-4);
        let bad = SceneListener {
            zones: vec![SceneZone {
                min_distance: 5.0,
                max_distance: 1.0,
                ..zone
            }],
            ..SceneListener::default()
        };
        assert!(audio.set_listener(bad).is_err());
    }

    #[test]
    fn plays_on_start_follows_requests_and_mixes_in_3d() {
        let game = game();
        let clip = Clip::tone(48000, 440.0, 0.5).unwrap();
        let (mut mixer, mut audio) = SceneAudio::prepare(
            vec![clip],
            vec![source(1, true, true), source(2, false, false)],
        )
        .unwrap();
        let listener = camera_listener([0.0, 0.0, 5.0], [0.0, 0.0, 0.0]);
        let apply = |mixer: &mut Mixer, batch: CommandBatch| {
            for &command in batch.as_slice() {
                mixer.apply(command).unwrap();
            }
        };
        // The looping source at x = -3 starts and sounds left.
        let batch = audio.update(&game, listener, &[], 0.0).unwrap();
        apply(&mut mixer, batch);
        assert_eq!(mixer.active_voices(), 1);
        let mut frames = [[0.0f32; 2]; 2400];
        mixer.render(&mut frames);
        let energy = |channel: usize| frames.iter().map(|frame| frame[channel].abs()).sum::<f32>();
        assert!(
            energy(0) > energy(1) * 1.5,
            "left {} right {}",
            energy(0),
            energy(1)
        );

        // A script plays the one-shot and stops the loop.
        let requests = [
            SoundRequest {
                node: 2,
                play: true,
            },
            SoundRequest {
                node: 1,
                play: false,
            },
        ];
        let batch = audio.update(&game, listener, &requests, 0.1).unwrap();
        apply(&mut mixer, batch);
        assert_eq!(mixer.active_voices(), 1);
        assert_eq!(audio.playing(0.2), 1);
        // The one-shot ends after its length; no updates after that.
        assert_eq!(audio.playing(1.0), 0);
        let batch = audio.update(&game, listener, &[], 1.0).unwrap();
        assert!(batch
            .as_slice()
            .iter()
            .all(|command| !matches!(command, Command::Source { .. })));
        let stop = audio.stop_all().unwrap();
        assert!(stop.as_slice().is_empty());
        let _ = Input::default();
    }

    #[test]
    fn scripts_request_sounds_through_ctx() {
        let node = |id: u32| Node {
            id,
            name: format!("N{id}"),
            parent: None,
            transform: Transform::default(),
            asset: None,
        };
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![node(1), node(2)],
        })
        .unwrap();
        let script = crate::behaviors::ScriptSource {
            node: 2,
            path: "Scripts/bell.rhai".into(),
            source: "fn update(ctx) { if ctx.time > 0.0 { ctx.stop_sound = true; } \
                     else { ctx.play_sound = true; } ctx }"
                .into(),
            ..Default::default()
        };
        let mut game = Game::with_setup(&scene, &Rules::physics_only(Vec::new()), |setup| {
            setup.set_behaviors(std::slice::from_ref(&script))
        })
        .unwrap();
        game.step(Input::default()).unwrap();
        game.step(Input::default()).unwrap();
        assert_eq!(
            game.drain_sound_requests(),
            [
                SoundRequest {
                    node: 2,
                    play: true
                },
                SoundRequest {
                    node: 2,
                    play: false
                }
            ]
        );
        assert!(game.drain_sound_requests().is_empty());
    }

    #[test]
    fn rejects_bad_sources() {
        let clip = Clip::tone(48000, 440.0, 0.1).unwrap();
        let mut bad = source(1, false, true);
        bad.clip = Some(3);
        assert!(SceneAudio::prepare(vec![clip.clone()], vec![bad]).is_err());
        let mut loud = source(1, false, true);
        loud.volume = 4.0;
        assert!(SceneAudio::prepare(vec![clip], vec![loud]).is_err());
    }
}
