//! Audio Source components of a scene bound to one Game: play on start,
//! script requests (`ctx.play_sound` / `ctx.stop_sound`), 3D positions that
//! follow moving objects, and the listener. Produces bounded mixer command
//! batches; hosts send them to a device or a headless mixer. No decoding,
//! file access or allocation-heavy work happens per frame.
use crate::behaviors::SoundRequest;
use crate::Game;
use axiom_audio::{Clip, Command, CommandBatch, Effects, Listener, Mixer, Reverb, Source};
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

/// A sounding voice.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Playing {
    source: usize,
    /// The time (host clock, seconds) it ends, infinity while looping.
    end: f64,
    /// The volume of a one-shot over the source's own sound.
    shot: Option<f32>,
    /// Volume and pitch it was last given.
    look: [f32; 2],
}

/// A clip: its path, and once the mixer has it the number it has there with
/// its length in seconds.
#[derive(Debug, Clone, Default, PartialEq)]
struct Track {
    path: String,
    ready: Option<(usize, f64)>,
    asked: bool,
    /// A sound waits for it.
    urgent: bool,
}

/// Most sounds that wait for clips to be read.
const MAX_WAITING: usize = 256;

pub struct SceneAudio {
    sources: Vec<SceneSource>,
    /// The clips sources name by their number.
    tracks: Vec<Track>,
    /// Sounds waiting for their clip: source and the volume of a one-shot.
    waiting: Vec<(usize, Option<f32>)>,
    /// What each voice slot plays; None when silent.
    playing: Vec<Option<Playing>>,
    /// How often each source's object had entered the game when it was
    /// last looked at (None: it was out of it).
    seen: Vec<Option<u32>>,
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
        for source in &sources {
            if source.clip.is_some_and(|clip| clip >= lengths.len()) {
                return Err(Error("audio source refers to an unknown clip".into()));
            }
            Self::source(source, None).validate()?;
        }
        Ok(Self {
            seen: vec![None; sources.len()],
            sources,
            tracks: lengths
                .into_iter()
                .enumerate()
                .map(|(at, length)| Track {
                    ready: Some((at, length)),
                    asked: true,
                    ..Default::default()
                })
                .collect(),
            waiting: Vec::new(),
            playing: vec![None; 32],
            epoch: None,
            paused: false,
            listener: SceneListener::default(),
        })
    }

    /// Bindings for clips that are still to be read, by their paths: a sound
    /// that starts before waits for its own (see
    /// [`SceneAudio::next_wanted`]).
    pub fn unread(paths: &[String], sources: Vec<SceneSource>) -> Result<Self> {
        let mut scene = Self::new(vec![0.0; paths.len()], sources)?;
        for (track, path) in scene.tracks.iter_mut().zip(paths) {
            *track = Track {
                path: path.clone(),
                ..Default::default()
            };
        }
        Ok(scene)
    }

    /// Name the clips there are, so that others can say they use them.
    pub fn name_clips(&mut self, paths: &[String]) {
        for (track, path) in self.tracks.iter_mut().zip(paths) {
            track.path.clone_from(path);
        }
    }

    /// The number of a clip by its path; one that is not there yet is asked
    /// for (see [`SceneAudio::wanted`]).
    fn track(&mut self, path: &str) -> usize {
        let known = self.tracks.iter().position(|track| track.path == path);
        known.unwrap_or_else(|| {
            self.tracks.push(Track {
                path: path.to_owned(),
                ..Default::default()
            });
            self.tracks.len() - 1
        })
    }

    /// Take the sources of objects that joined the game in; their clip
    /// numbers are places in `paths`. Sources of the same objects go.
    pub fn grow(&mut self, paths: &[String], sources: Vec<SceneSource>) -> Result<()> {
        let mut sources = sources;
        for source in &mut sources {
            Self::source(source, None).validate()?;
            source.clip = match source.clip {
                Some(clip) => {
                    let path = paths.get(clip);
                    let path =
                        path.ok_or_else(|| Error("audio source refers to an unknown clip".into()))?;
                    Some(self.track(path))
                }
                None => None,
            };
        }
        self.seen.resize(self.sources.len() + sources.len(), None);
        self.sources.append(&mut sources);
        Ok(())
    }

    /// Let go of the sources of objects. The commands silence them.
    pub fn part_with(&mut self, gone: impl Fn(u32) -> bool) -> Result<CommandBatch> {
        let mut batch = CommandBatch::default();
        let mut next = 0;
        let moved: Vec<Option<usize>> = self
            .sources
            .iter()
            .map(|source| {
                (!gone(source.node)).then(|| {
                    next += 1;
                    next - 1
                })
            })
            .collect();
        for (slot, playing) in self.playing.iter_mut().enumerate() {
            let Some(sound) = playing else {
                continue;
            };
            match moved[sound.source] {
                Some(source) => sound.source = source,
                None => {
                    *playing = None;
                    batch.push(Command::Stop { slot })?;
                }
            }
        }
        self.waiting.retain_mut(|(source, _)| match moved[*source] {
            Some(at) => {
                *source = at;
                true
            }
            None => false,
        });
        let mut at = moved.iter();
        self.seen.retain(|_| at.next().is_some_and(Option::is_some));
        self.sources.retain(|source| !gone(source.node));
        Ok(batch)
    }

    /// The clips to read, each told once.
    pub fn wanted(&mut self) -> Vec<String> {
        let mut paths = Vec::new();
        for track in &mut self.tracks {
            if !std::mem::replace(&mut track.asked, true) {
                paths.push(track.path.clone());
            }
        }
        paths
    }

    /// The next clip to read: first one a sound waits for.
    pub fn next_wanted(&mut self) -> Option<String> {
        let unasked = |track: &&mut Track| !track.asked;
        let mut left = self.tracks.iter_mut().filter(unasked);
        let first = left.next()?;
        let next = if first.urgent {
            first
        } else {
            left.find(|track| track.urgent).unwrap_or(first)
        };
        next.asked = true;
        Some(next.path.clone())
    }

    /// The mixer has a clip now, under a number and so many seconds long.
    pub fn clip_ready(&mut self, path: &str, number: usize, seconds: f64) {
        for track in &mut self.tracks {
            if track.path == path && track.ready.is_none() {
                track.ready = Some((number, seconds));
            }
        }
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
    /// Listener. Starts play-on-start sources when their object enters the
    /// game, applies script requests, follows 3D sources and the volume
    /// and pitch scripts set.
    pub fn update(
        &mut self,
        game: &Game,
        listener: Listener,
        requests: &[SoundRequest],
        now: f64,
    ) -> Result<CommandBatch> {
        self.update_with(game, listener, requests, &[], now)
    }

    /// [`SceneAudio::update`] with one-shots (`ctx.play_one_shot`).
    pub fn update_with(
        &mut self,
        game: &Game,
        listener: Listener,
        requests: &[SoundRequest],
        shots: &[crate::OneShot],
        now: f64,
    ) -> Result<CommandBatch> {
        let listener = self
            .listener
            .node
            .and_then(|node| node_listener(game, node))
            .unwrap_or(listener);
        listener.validate()?;
        let mut batch = CommandBatch::default();
        // As many as the project wants; those beyond fall silent.
        let voices = game.audio_voices().clamp(1, axiom_audio::MAX_VOICES);
        for slot in voices..self.playing.len() {
            if self.playing[slot].take().is_some() {
                batch.push(Command::Stop { slot })?;
            }
        }
        self.playing.resize(voices, None);
        let mut pending: Vec<Option<Command>> = vec![None; voices];
        if self.epoch != Some(game.reset_epoch()) {
            self.epoch = Some(game.reset_epoch());
            for (slot, playing) in self.playing.iter_mut().enumerate() {
                if playing.take().is_some() {
                    pending[slot] = Some(Command::Stop { slot });
                }
            }
            self.seen.fill(None);
            self.waiting.clear();
        }
        // One-shots that ended are silent in the mixer too.
        for playing in &mut self.playing {
            if playing.is_some_and(|playing| playing.end <= now) {
                *playing = None;
            }
        }
        for source in 0..self.sources.len() {
            let incarnation = game.incarnation(self.sources[source].node);
            if incarnation == self.seen[source] {
                continue;
            }
            self.seen[source] = incarnation;
            self.stop(source, true, &mut pending);
            if incarnation.is_some() && self.sources[source].play_on_start {
                self.start(source, game, now, None, &mut pending);
            }
        }
        for request in requests {
            for source in 0..self.sources.len() {
                if self.sources[source].node != request.node || self.seen[source].is_none() {
                    continue;
                }
                if request.play {
                    self.start(source, game, now, None, &mut pending);
                } else {
                    self.stop(source, false, &mut pending);
                }
            }
        }
        // Sounds whose clip is there by now.
        for (source, shot) in std::mem::take(&mut self.waiting) {
            if self.seen[source].is_some() {
                self.start(source, game, now, shot, &mut pending);
            }
        }
        for shot in shots {
            let source = (0..self.sources.len())
                .find(|&at| self.sources[at].node == shot.node && self.seen[at].is_some());
            if let Some(source) = source {
                self.start(source, game, now, Some(shot.volume), &mut pending);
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
        for (slot, command) in pending.iter_mut().enumerate() {
            let Some(playing) = &mut self.playing[slot] else {
                continue;
            };
            let source = &self.sources[playing.source];
            let look = volume_and_pitch(game, source);
            // Keep a margin so a one-shot is never updated after it ended.
            if command.is_some()
                || !(source.spatial || look != playing.look)
                || playing.end - now < 0.1
            {
                continue;
            }
            let position = node_position(game, source.node);
            if source.spatial && position.is_none() {
                continue;
            }
            if look[1] != playing.look[1] && playing.end.is_finite() {
                playing.end = now + (playing.end - now) * f64::from(playing.look[1] / look[1]);
            }
            playing.look = look;
            *command = Some(Command::Source {
                slot,
                source: sounding(source, position, look, playing.shot),
            });
        }
        for command in pending.into_iter().flatten() {
            batch.push(command)?;
        }
        Ok(batch)
    }

    /// The slot for a new sound: the source's own one again, its index
    /// when free, any free one, else the sound that ends first.
    fn slot(&self, source: usize, shot: bool) -> usize {
        let own = (!shot)
            .then(|| {
                self.playing.iter().position(|playing| {
                    playing
                        .is_some_and(|playing| playing.source == source && playing.shot.is_none())
                })
            })
            .flatten();
        own.or_else(|| {
            (!shot && self.playing.get(source).is_some_and(Option::is_none)).then_some(source)
        })
        .or_else(|| self.playing.iter().rposition(Option::is_none))
        .unwrap_or_else(|| {
            (0..self.playing.len())
                .min_by(|&a, &b| {
                    let end = |slot: usize| self.playing[slot].map_or(0.0, |playing| playing.end);
                    end(a).total_cmp(&end(b))
                })
                .unwrap_or(0)
        })
    }

    fn start(
        &mut self,
        index: usize,
        game: &Game,
        now: f64,
        shot: Option<f32>,
        pending: &mut [Option<Command>],
    ) {
        let source = self.sources[index];
        // The clip a script gave the object goes before its own.
        let given = game
            .look(source.node)
            .and_then(|look| look.audio.as_ref()?.clip.clone());
        let clip = match given.as_deref() {
            Some("") => None,
            Some(path) => Some(self.track(path)),
            None => source.clip,
        };
        let Some(clip) = clip else {
            return;
        };
        let Some((clip, seconds)) = self.tracks[clip].ready else {
            self.tracks[clip].urgent = true;
            if shot.is_none() {
                self.waiting
                    .retain(|(at, shot)| *at != index || shot.is_some());
            }
            if self.waiting.len() < MAX_WAITING {
                self.waiting.push((index, shot));
            }
            return;
        };
        let slot = self.slot(index, shot.is_some());
        let look = volume_and_pitch(game, &source);
        let length = seconds / f64::from(look[1]);
        self.playing[slot] = Some(Playing {
            source: index,
            end: if source.looping && shot.is_none() {
                f64::INFINITY
            } else {
                now + length
            },
            shot,
            look,
        });
        pending[slot] = Some(Command::Play {
            slot,
            clip,
            source: sounding(&source, node_position(game, source.node), look, shot),
        });
    }

    /// Silence a source (`all`: its one-shots too).
    fn stop(&mut self, source: usize, all: bool, pending: &mut [Option<Command>]) {
        self.waiting
            .retain(|(at, shot)| *at != source || (shot.is_some() && !all));
        for (slot, (playing, command)) in self.playing.iter_mut().zip(pending).enumerate() {
            let mine = playing
                .is_some_and(|playing| playing.source == source && (all || playing.shot.is_none()));
            if mine {
                *playing = None;
                *command = Some(Command::Stop { slot });
            }
        }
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
            .filter(|playing| playing.is_some_and(|playing| playing.end > now))
            .count()
    }
}

/// The volume and pitch of a source now: a script's or its own, with the
/// volumes of its group and of all sounds.
fn volume_and_pitch(game: &Game, source: &SceneSource) -> [f32; 2] {
    game.look(source.node)
        .and_then(|look| look.audio.as_ref())
        .map_or_else(
            || {
                let volume = game.sound_volume(crate::app::SOUNDS);
                [source.volume * volume, source.pitch]
            },
            |audio| [audio.volume * game.sound_volume(&audio.group), audio.pitch],
        )
}

fn sounding(
    source: &SceneSource,
    position: Option<[f32; 3]>,
    [volume, pitch]: [f32; 2],
    shot: Option<f32>,
) -> Source {
    Source {
        gain: (volume * shot.unwrap_or(1.0)).clamp(0.0, 1.0),
        pitch,
        looping: source.looping && shot.is_none(),
        ..SceneAudio::source(source, position)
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
    root: std::path::PathBuf,
    /// Clips being read, and read ones the mixer has no room for yet.
    loading: Vec<(String, crate::jobs::Job<Clip>)>,
    read: Vec<(String, Clip)>,
    clips: usize,
    errors: Vec<String>,
}

#[cfg(feature = "device-audio")]
impl DeviceSceneAudio {
    pub fn open(
        clips: Vec<Clip>,
        sources: Vec<SceneSource>,
        listener: SceneListener,
    ) -> Result<Self> {
        let count = clips.len();
        let (mixer, mut scene) = SceneAudio::prepare(clips, sources)?;
        scene.set_listener(listener)?;
        Ok(Self {
            output: axiom_audio::output::Output::open(mixer)?,
            scene,
            clock: std::time::Instant::now(),
            root: Default::default(),
            loading: Vec::new(),
            read: Vec::new(),
            clips: count,
            errors: Vec::new(),
        })
    }

    /// A device for sounds whose files are read in the background, by their
    /// paths under `root`: the game does not wait for them.
    pub fn open_unread(
        root: &std::path::Path,
        paths: &[String],
        sources: Vec<SceneSource>,
        listener: SceneListener,
    ) -> Result<Self> {
        let mut audio = Self::open(Vec::new(), Vec::new(), listener.clone())?;
        audio.scene = SceneAudio::unread(paths, sources)?;
        audio.scene.set_listener(listener)?;
        audio.root = root.to_owned();
        Ok(audio)
    }

    /// [`Self::open_unread`] on the device another scene had. That one is
    /// silent then.
    pub fn go_on_unread(
        mut self,
        root: &std::path::Path,
        paths: &[String],
        sources: Vec<SceneSource>,
        listener: SceneListener,
    ) -> Result<Self> {
        let (mixer, mut scene) = SceneAudio::prepare(Vec::new(), Vec::new())?;
        scene.set_listener(listener.clone())?;
        self.output.replace(mixer)?;
        let mut scene = SceneAudio::unread(paths, sources)?;
        scene.set_listener(listener)?;
        Ok(Self {
            output: self.output,
            scene,
            clock: std::time::Instant::now(),
            root: root.to_owned(),
            loading: Vec::new(),
            read: Vec::new(),
            clips: 0,
            errors: Vec::new(),
        })
    }

    /// Where the files of clips are that are asked for later, and what the
    /// clips given at the start are called.
    pub fn with_files(mut self, root: &std::path::Path, paths: &[String]) -> Self {
        self.root = root.to_owned();
        self.scene.name_clips(paths);
        self
    }

    /// Take the sources of objects that joined the game in.
    pub fn grow(&mut self, paths: &[String], sources: Vec<SceneSource>) -> Result<()> {
        self.scene.grow(paths, sources)
    }

    pub fn part_with(&mut self, gone: impl Fn(u32) -> bool) -> Result<()> {
        let batch = self.scene.part_with(gone)?;
        self.output.try_send_batch(&batch).map(|_| ())
    }

    /// Clips that could not be read, since the last time.
    pub fn take_errors(&mut self) -> Vec<String> {
        std::mem::take(&mut self.errors)
    }

    fn read_clips(&mut self) -> Result<()> {
        // Two at a time: the rest of the game wants its cores too.
        while self.loading.len() < 2 {
            let Some(path) = self.scene.next_wanted() else {
                break;
            };
            let (root, name) = (self.root.clone(), path.clone());
            let job = crate::jobs::Job::start(move || {
                Clip::load(&axiom_assets::resolve_file(
                    &root,
                    std::path::Path::new(&name),
                )?)
            });
            self.loading.push((path, job));
        }
        let mut waiting = Vec::new();
        for (path, job) in std::mem::take(&mut self.loading) {
            match job.take() {
                Some(Ok(clip)) => self.read.push((path, clip)),
                Some(Err(error)) => self.errors.push(format!("{path}: {error}")),
                None => waiting.push((path, job)),
            }
        }
        self.loading = waiting;
        while let Some((path, clip)) = self.read.first() {
            if self.clips >= axiom_audio::MAX_CLIPS {
                self.errors.push(format!(
                    "{path}: a scene has at most {} sounds",
                    axiom_audio::MAX_CLIPS
                ));
                self.read.remove(0);
                continue;
            }
            if !self.output.try_add_clip(clip.clone())? {
                break;
            }
            let seconds = f64::from(clip.seconds());
            self.scene.clip_ready(path, self.clips, seconds);
            self.clips += 1;
            self.read.remove(0);
        }
        Ok(())
    }

    /// Send this frame's commands; a full queue drops the frame's updates
    /// (positions are re-sent next frame; play requests retry).
    pub fn update(&mut self, game: &Game, listener: Listener) -> Result<()> {
        self.read_clips()?;
        let requests = game.drain_sound_requests();
        let now = self.clock.elapsed().as_secs_f64();
        let shots = game.drain_one_shots();
        let batch = self
            .scene
            .update_with(game, listener, &requests, &shots, now)?;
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

    /// A sound is as loud as itself, its group and all sounds together, also
    /// one that plays already.
    #[test]
    fn groups_and_the_master_volume_reach_the_mixer() {
        let node = |id: u32| Node {
            id,
            name: format!("N{id}"),
            parent: None,
            transform: Transform::default(),
            asset: None,
        };
        let nodes = vec![node(1), node(2)];
        let scene = Scene::new(Document { version: 1, nodes }).unwrap();
        let look = |group: &str| crate::Look {
            audio: Some(crate::AudioLook {
                volume: 0.5,
                pitch: 1.0,
                clip: None,
                group: group.into(),
            }),
            ..Default::default()
        };
        let mut game = Game::with_setup(&scene, &Rules::physics_only(Vec::new()), |setup| {
            setup.set_looks([(1, look("music")), (2, look("steps"))].into())
        })
        .unwrap();
        let sources = vec![source(1, true, true), source(2, true, true)];
        let mut audio = SceneAudio::new(vec![1.0], sources).unwrap();
        let gains = |audio: &mut SceneAudio, game: &Game, now: f64| -> Vec<f32> {
            let batch = audio.update(game, Listener::default(), &[], now).unwrap();
            let commands = batch.as_slice().iter();
            commands
                .filter_map(|command| match command {
                    Command::Play { source, .. } | Command::Source { source, .. } => {
                        Some(source.gain)
                    }
                    _ => None,
                })
                .collect()
        };
        assert_eq!(gains(&mut audio, &game, 0.0), [0.5, 0.5]);
        // The project's, then what the player chose instead.
        let project = [("master", 0.5), ("music", 0.5)];
        game.set_sound_volumes(
            project
                .map(|(name, volume)| (name.to_owned(), volume))
                .into(),
        );
        assert_eq!(gains(&mut audio, &game, 0.1), [0.125, 0.25]);
        let mut chosen = game.app_choices().clone();
        chosen.master_volume = Some(1.0);
        chosen.group_volumes.insert("steps".into(), 0.0);
        game.set_app_choices(chosen);
        assert_eq!(gains(&mut audio, &game, 0.2), [0.25, 0.0]);
    }

    /// As many sounds as the project wants; one too many takes the place of
    /// the one that ends first.
    #[test]
    fn the_number_of_voices_is_the_projects() {
        let mut game = game();
        let sources = (0..100).map(|_| source(1, true, true)).collect();
        let mut audio = SceneAudio::new(vec![1.0], sources).unwrap();
        audio.update(&game, Listener::default(), &[], 0.0).unwrap();
        assert_eq!(audio.playing(0.1), 32);
        game.set_audio_voices(200);
        audio.epoch = None;
        audio.update(&game, Listener::default(), &[], 0.2).unwrap();
        assert_eq!(audio.playing(0.3), 100);
        // Fewer again: the others are silenced, not forgotten in the mixer.
        game.set_audio_voices(10);
        let batch = audio.update(&game, Listener::default(), &[], 0.4).unwrap();
        let stops = batch.as_slice().iter();
        let stops = stops.filter(|command| matches!(command, Command::Stop { .. }));
        assert_eq!((stops.count(), audio.playing(0.5)), (90, 10));
    }

    /// A game starts with none of its sounds read; what is to be heard comes
    /// first.
    #[test]
    fn unread_sounds_are_asked_for_by_who_waits() {
        let mut game = game();
        let paths = ["a.wav", "b.wav", "music.ogg"].map(String::from);
        let clip = |at, start| SceneSource {
            clip: Some(at),
            ..source(1, false, start)
        };
        let sources = vec![clip(0, false), clip(1, false), clip(2, true)];
        let mut audio = SceneAudio::unread(&paths, sources).unwrap();
        let batch = audio.update(&game, Listener::default(), &[], 0.0).unwrap();
        let plays = |batch: &CommandBatch| {
            let commands = batch.as_slice().iter();
            commands
                .filter(|command| matches!(command, Command::Play { clip: 5, .. }))
                .count()
        };
        assert_eq!(plays(&batch), 0);
        let mut asked: Vec<String> = Vec::new();
        while let Some(path) = audio.next_wanted() {
            asked.push(path);
        }
        assert_eq!(asked, ["music.ogg", "a.wav", "b.wav"]);
        audio.clip_ready("music.ogg", 5, 60.0);
        game.step(Input::default()).unwrap();
        let batch = audio.update(&game, Listener::default(), &[], 0.1).unwrap();
        assert_eq!((plays(&batch), audio.playing(59.0)), (1, 1));
        let wrong = SceneAudio::unread(&paths, vec![clip(3, true)]);
        assert!(wrong.is_err());
    }

    #[test]
    fn sources_join_wait_for_their_clip_and_leave() {
        let game = game();
        let mut audio = SceneAudio::new(vec![1.0], vec![source(1, true, true)]).unwrap();
        audio.name_clips(&["a.wav".into()]);
        let plays = |batch: &CommandBatch| -> Vec<usize> {
            let commands = batch.as_slice().iter();
            commands
                .filter_map(|command| match command {
                    Command::Play { clip, .. } => Some(*clip),
                    _ => None,
                })
                .collect()
        };
        let batch = audio.update(&game, Listener::default(), &[], 0.0).unwrap();
        assert_eq!(plays(&batch), [0]);
        // Clip 0 of the new objects is another file, clip 1 the known one.
        let paths = ["b.wav".to_owned(), "a.wav".to_owned()];
        let known = SceneSource {
            clip: Some(1),
            ..source(2, true, true)
        };
        audio
            .grow(&paths, vec![source(2, true, true), known])
            .unwrap();
        assert_eq!(audio.wanted(), ["b.wav"]);
        assert!(audio.wanted().is_empty(), "asked for once");
        let batch = audio.update(&game, Listener::default(), &[], 0.1).unwrap();
        assert_eq!(plays(&batch), [0]);
        audio.clip_ready("b.wav", 7, 1.0);
        let batch = audio.update(&game, Listener::default(), &[], 0.2).unwrap();
        assert_eq!(plays(&batch), [7]);
        let batch = audio.part_with(|node| node == 2).unwrap();
        assert_eq!(batch.as_slice().len(), 2, "both are silenced");
        assert_eq!((audio.sources().len(), audio.playing(0.3)), (1, 1));
        let wrong = SceneSource {
            clip: Some(5),
            ..source(2, true, true)
        };
        assert!(audio.grow(&paths, vec![wrong]).is_err());
    }
}
