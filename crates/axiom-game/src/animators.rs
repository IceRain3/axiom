//! Animator components (Unity's Animator, simplified): an object plays
//! imported clips (`.aanim`) on its child hierarchy. Clips address nodes by
//! path from the Animator's object, so every placed copy of a model
//! animates its own bones. Settings are authored data; playback runs at the
//! fixed step without JSON or allocation per frame.
use crate::animator_machine::{Machine, MachineView};
use axiom_animation::avatar::Avatar;
use axiom_animation::controller::{Controller, ParameterKind};
use axiom_animation::ik::{Body, Part, Place, Reach};
use axiom_animation::model::Value as ClipValue;
use axiom_animation::model::{
    events_on, BoundClip, Clock, ModelClip, Pose, Property, Rig, RigNode, Wrap,
};
use axiom_animation::root_motion::{RootMotion, Way};
use axiom_core::{Error, Result};
use axiom_scene::Document;
use glam::{Mat4, Quat, Vec3};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

pub const MAX_ANIMATORS: usize = 512;
/// Bytes the keys of all clips of a game take at most.
pub const MAX_CLIP_BYTES: usize = 1 << 30;
/// Each layer costs a pose on every tick.
pub const MAX_ANIMATOR_LAYERS: usize = 32;
pub const MAX_ANIMATION_SPEED: f32 = 10.0;
/// The longest change from one clip to another, in seconds.
pub const MAX_ANIMATION_FADE: f32 = 10.0;

fn yes() -> bool {
    true
}

fn one() -> f32 {
    1.0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnimatorSettings {
    /// Clip files (`.aanim`) under the asset root.
    #[serde(default)]
    pub clips: Vec<String>,
    /// Index of the clip played on start.
    #[serde(default)]
    pub clip: usize,
    #[serde(default = "yes")]
    pub play_on_start: bool,
    #[serde(default = "yes")]
    pub looping: bool,
    #[serde(default = "one")]
    pub speed: f32,
    /// How clips end (a legacy Animation component's wrap mode).
    #[serde(default, skip_serializing_if = "is_default_wrap")]
    pub wrap: axiom_animation::model::Wrap,
    /// Clips of their own over the main one, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<AnimatorLayer>,
    /// The avatar (`.aavatar`) of its skeleton: how its bones stand in rest
    /// and which part of a body each is. None: found by the names of the
    /// bones and from how they stand in the scene.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    /// The way its clips take the character moves the object instead of the
    /// bones.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub root_motion: bool,
    /// The bone whose way that is, by its path or name. None: the topmost of
    /// those that carry the body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_bone: Option<String>,
    /// Bones its meshes hang on, by their paths; hosts fill it when nothing
    /// else tells which carry the body.
    #[serde(skip)]
    pub weighted: Vec<String>,
    /// The graph of states (`.acontroller`) that says which clips play. None:
    /// scripts do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub controller: Option<String>,
    /// [`Self::controller`], read.
    #[serde(skip)]
    pub graph: Option<Arc<Controller>>,
}

/// Plays a clip of its own on some of the bones, over the main one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AnimatorLayer {
    pub name: String,
    /// Bones, by path or name, that it moves with all under them. None: all.
    pub bones: Vec<String>,
    /// 0 to 1.
    pub weight: f32,
    /// Added to what is below instead of taking its place.
    pub additive: bool,
    /// Its clips repeat, unless they are played otherwise.
    pub looping: bool,
    /// The clip played on start.
    pub clip: Option<usize>,
}

impl Default for AnimatorLayer {
    fn default() -> Self {
        Self {
            name: String::new(),
            bones: Vec::new(),
            weight: 1.0,
            additive: false,
            looping: false,
            clip: None,
        }
    }
}

impl AnimatorLayer {
    pub fn validate(&self) -> Result<()> {
        let named = |name: &str, most: usize| !name.trim().is_empty() && name.len() <= most;
        if !named(&self.name, 128) || !self.bones.iter().all(|bone| named(bone, 1024)) {
            return Err(Error(
                "a layer of an Animator and its bones need names".into(),
            ));
        }
        if !(0.0..=1.0).contains(&self.weight) {
            return Err(Error(format!(
                "the weight of layer {} must be 0 to 1, it is {}",
                self.name, self.weight
            )));
        }
        Ok(())
    }
}

fn is_default_wrap(wrap: &axiom_animation::model::Wrap) -> bool {
    *wrap == axiom_animation::model::Wrap::Default
}

impl Default for AnimatorSettings {
    fn default() -> Self {
        Self {
            clips: Vec::new(),
            clip: 0,
            play_on_start: true,
            looping: true,
            speed: 1.0,
            wrap: Default::default(),
            layers: Vec::new(),
            avatar: None,
            root_motion: false,
            root_bone: None,
            weighted: Vec::new(),
            controller: None,
            graph: None,
        }
    }
}

/// A relative clip path inside the asset root.
pub fn valid_clip_path(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".aanim") && inside(path)
}

fn inside(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 512
        && !path.starts_with(['/', '\\'])
        && !path.contains(':')
        && !path.split(['/', '\\']).any(|part| part == "..")
}

impl AnimatorSettings {
    pub fn validate(&self) -> Result<()> {
        if let Some(path) = self.clips.iter().find(|path| !valid_clip_path(path)) {
            return Err(Error(format!(
                "animation clip {path} must be an .aanim file under the project"
            )));
        }
        let avatar = self.avatar.as_ref();
        let avatar = avatar.filter(|path| !path.ends_with(".aavatar") || !inside(path));
        if let Some(path) = avatar {
            return Err(Error(format!(
                "the avatar {path} must be an .aavatar file under the project"
            )));
        }
        let bone = self.root_bone.as_ref();
        if bone.is_some_and(|bone| bone.trim().is_empty() || bone.len() > 1024) {
            return Err(Error(
                "the root bone of an Animator needs the name of a bone; none: it is found".into(),
            ));
        }
        let controller = self.controller.as_ref();
        let controller = controller.filter(|path| !path.ends_with(".acontroller") || !inside(path));
        if let Some(path) = controller {
            return Err(Error(format!(
                "the controller {path} must be an .acontroller file under the project"
            )));
        }
        if self.clip >= self.clips.len().max(1) {
            return Err(Error("the Animator's start clip is out of range".into()));
        }
        if !self.speed.is_finite() || self.speed.abs() > MAX_ANIMATION_SPEED {
            return Err(Error(format!(
                "animation speed must be within ±{MAX_ANIMATION_SPEED}"
            )));
        }
        check_layers(self.layers.len())?;
        for (at, layer) in self.layers.iter().enumerate() {
            layer.validate()?;
            if self.layers[..at]
                .iter()
                .any(|other| other.name == layer.name)
            {
                return Err(Error(format!("two layers are called {}", layer.name)));
            }
            if layer.clip.is_some_and(|clip| clip >= self.clips.len()) {
                return Err(Error(format!("layer {} has no such clip", layer.name)));
            }
        }
        Ok(())
    }
}

fn check_layers(count: usize) -> Result<()> {
    if count > MAX_ANIMATOR_LAYERS {
        return Err(Error(format!(
            "an Animator has at most {MAX_ANIMATOR_LAYERS} layers, this one has {count}; play several clips one after another on one layer"
        )));
    }
    Ok(())
}

/// How a clip is played.
#[derive(Debug, Clone, PartialEq)]
pub struct Play {
    /// Its name, or its file.
    pub clip: String,
    /// Seconds to go over to it.
    pub fade: f32,
    /// None: the main one.
    pub layer: Option<String>,
    /// Times the speed of the Animator.
    pub speed: f32,
    /// None: as the Animator or its layer is set.
    pub looping: Option<bool>,
    /// Where it begins, in seconds.
    pub time: Option<f32>,
    /// From the start even when it plays already.
    pub restart: bool,
    /// The layer keeps the last pose of a clip that has ended.
    pub hold: bool,
}

impl Play {
    pub fn new(clip: String, fade: f32) -> Self {
        Self {
            clip,
            fade,
            layer: None,
            speed: 1.0,
            looping: None,
            time: None,
            restart: false,
            hold: false,
        }
    }
}

/// What a layer does now.
#[derive(Debug, Clone, PartialEq)]
pub struct LayerStatus {
    pub clip: Option<String>,
    /// The state of a layer of the controller.
    pub state: Option<String>,
    pub time: f32,
    pub duration: f32,
    pub playing: bool,
    pub weight: f32,
    /// How much of its weight it has: less while it comes and goes.
    pub share: f32,
}

/// What a script asked its Animator to do: `ctx.play_animation = "Walk"`,
/// `ctx.play_animation("Walk", 0.2)` or `ctx.stop_animation = true`.
#[derive(Debug, Clone, PartialEq)]
pub enum AnimationAction {
    Play(String),
    /// Go over to a clip within some seconds (Unity's
    /// `CrossFadeInFixedTime`).
    CrossFade(String, f32),
    With(Play),
    Stop,
    /// A layer goes within some seconds.
    StopLayer(String, f32),
}

#[derive(Debug, Clone, PartialEq)]
pub struct AnimationRequest {
    pub node: u32,
    pub action: AnimationAction,
}

/// Playback state of one Animator, for inspectors and agents.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AnimatorStatus {
    /// Of a mix the clip with the most of it.
    pub clip: Option<String>,
    /// The state of the controller, when it has one.
    pub state: Option<String>,
    pub time: f32,
    pub duration: f32,
    pub playing: bool,
    /// Going over from another clip or pose.
    pub fading: bool,
    /// Bone channels whose node is missing (renamed or deleted).
    pub missing: usize,
    /// The clip was made for another humanoid and is retargeted.
    pub retargeted: bool,
}

/// Where a hand, a foot or the look of a head is to go.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Goal {
    /// A place in the world.
    At(Vec3),
    /// An object, wherever it goes.
    Object(u32),
}

/// What a part of a body is held at until that is changed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hold {
    pub goal: Goal,
    /// In the world; None: as the clip has it.
    pub turn: Option<Quat>,
    pub weight: f32,
}

/// An event of a clip an Animator has passed.
#[derive(Debug, Clone, PartialEq)]
pub struct AnimationEvent {
    /// The object of the Animator.
    pub node: u32,
    pub clip: String,
    /// None: the main clip.
    pub layer: Option<String>,
    pub event: axiom_animation::model::ClipEvent,
}

/// A change from one clip to another under way.
struct Fade {
    /// The clip being left, which goes on meanwhile. None: from the pose
    /// the Animator had.
    from: Option<(usize, Clock)>,
    elapsed: f32,
    seconds: f32,
}

/// One clip after another, each going over to the next.
struct Track {
    current: Option<usize>,
    clock: Clock,
    /// The current clip has played to its end and stays there.
    ended: bool,
    /// It has just begun: what is at its very start is still to be told.
    fresh: bool,
    /// Speed of the current clip, times that of the Animator.
    rate: f32,
    fade: Option<Fade>,
    pose: Pose,
    /// The pose being left while `fade` is set.
    left: Pose,
}

pub(crate) type Clips = [Arc<BoundClip>];

/// The ways of the clips of an Animator, when these move its object.
pub(crate) struct Ways {
    /// By clip; None: it stays where it is.
    motions: Vec<Option<RootMotion>>,
    carriers: Vec<usize>,
    scratch: Pose,
}

impl Ways {
    fn new(rig: &Rig, clips: &Clips, carriers: Vec<usize>) -> Self {
        let of = |clip: &Arc<BoundClip>| RootMotion::of(rig, clip, &carriers);
        Self {
            motions: clips.iter().map(of).collect(),
            carriers,
            scratch: Pose::new(rig),
        }
    }

    /// The way of a clip from one time to another.
    pub fn of(&mut self, rig: &Rig, clips: &Clips, clip: usize, piece: [f32; 2]) -> Way {
        let motion = self.motions.get(clip).and_then(Option::as_ref);
        motion.map_or(Way::default(), |motion| {
            motion.way(rig, &clips[clip], piece, &mut self.scratch)
        })
    }

    /// Take the way out of a pose of the clip.
    pub fn hold(&self, rig: &Rig, clip: usize, pose: &mut Pose) {
        if let Some(motion) = self.motions.get(clip).and_then(Option::as_ref) {
            motion.hold(rig, pose);
        }
    }
}

/// Whether a clip repeats: as it is set, else as who plays it is.
pub(crate) fn repeats(clips: &Clips, clip: Option<usize>, player: bool) -> bool {
    let clip = clip.and_then(|index| clips.get(index));
    clip.and_then(|clip| clip.clip().looping).unwrap_or(player)
}

impl Track {
    fn new(rig: &Rig) -> Self {
        let pose = Pose::new(rig);
        Self {
            current: None,
            clock: Clock {
                time: 0.0,
                speed: 1.0,
                looping: true,
                playing: false,
                wrap: Default::default(),
            },
            ended: false,
            fresh: true,
            rate: 1.0,
            fade: None,
            left: pose.clone(),
            pose,
        }
    }

    fn begin(&mut self, clip: Option<usize>, settings: &AnimatorSettings, clips: &Clips) {
        self.fade = None;
        self.current = clip;
        self.ended = false;
        self.fresh = true;
        self.rate = 1.0;
        self.clock = Clock {
            time: 0.0,
            speed: settings.speed,
            looping: repeats(clips, clip, settings.looping),
            playing: clip.is_some(),
            wrap: settings.wrap,
        };
    }

    fn evaluate(&mut self, rig: &Rig, clips: &Clips, ways: Option<&Ways>) {
        let clip = |index: usize| clips.get(index).map(|clip| &**clip);
        self.pose
            .evaluate(rig, self.current.and_then(clip), self.clock.time);
        if let (Some(ways), Some(current)) = (ways, self.current) {
            ways.hold(rig, current, &mut self.pose);
        }
        if let Some(fade) = &self.fade {
            if let Some((from, clock)) = &fade.from {
                self.left.evaluate(rig, clip(*from), clock.time);
                if let Some(ways) = ways {
                    ways.hold(rig, *from, &mut self.left);
                }
            }
            let left = 1.0 - fade.elapsed / fade.seconds;
            self.pose.blend(rig, &self.left, left);
        }
    }

    /// Whether the pose is another one. `tell` gets the clip and the number of
    /// each event that is passed; a clip that is being left tells nothing.
    fn advance(
        &mut self,
        seconds: f32,
        clips: &Clips,
        mut ways: Option<(&Rig, &mut Ways, &mut Way)>,
        tell: &mut dyn FnMut(usize, usize),
    ) -> bool {
        let Some(clip) = self.current else {
            return false;
        };
        if !self.clock.playing && self.fade.is_none() {
            return false;
        }
        let played = self.clock.playing;
        let events = &clips[clip].clip().events;
        let mut gone = Way::default();
        if events.is_empty() && ways.is_none() {
            self.clock.advance(seconds, clips[clip].duration());
        } else {
            let mut fresh = self.fresh;
            let way = |piece, begins| {
                let begins = begins || std::mem::take(&mut fresh);
                events_on(events, piece, begins).for_each(|event| tell(clip, event));
                if let Some((rig, ways, _)) = &mut ways {
                    gone = gone.then(ways.of(rig, clips, clip, piece));
                }
            };
            self.clock.advance_by(seconds, clips[clip].duration(), way);
        }
        self.fresh = false;
        self.ended |= played && !self.clock.playing;
        if let Some(fade) = &mut self.fade {
            fade.elapsed += seconds;
            if let Some((clip, clock)) = &mut fade.from {
                let mut left = Way::default();
                clock.advance_by(seconds, clips[*clip].duration(), |piece, _| {
                    if let Some((rig, ways, _)) = &mut ways {
                        left = left.then(ways.of(rig, clips, *clip, piece));
                    }
                });
                let share = (fade.elapsed / fade.seconds).min(1.0);
                gone = left.mix(gone, share);
            }
            if fade.elapsed >= fade.seconds {
                self.fade = None;
            }
        }
        if let Some((.., way)) = ways {
            *way = gone;
        }
        true
    }

    /// Play a clip from its start, going over to it within `fade` seconds.
    /// The one that plays, or has ended and stays, is left as it is.
    fn play(&mut self, index: usize, restart: bool, fade: f32, clips: &Clips) -> bool {
        if !restart && self.current == Some(index) && (self.clock.playing || self.ended) {
            return false;
        }
        // One that has ended stays where it is while it is left.
        let stands = std::mem::take(&mut self.ended) || self.clock.playing;
        self.fresh = true;
        let was = self.fade.take();
        if fade > 0.0 {
            // A change interrupted by another goes on from where it was.
            let from = (was.is_none() && stands)
                .then_some(self.current)
                .flatten()
                .map(|clip| (clip, self.clock));
            if from.is_none() {
                self.left.copy_from(&self.pose);
            }
            self.fade = Some(Fade {
                from,
                elapsed: 0.0,
                seconds: fade,
            });
        }
        self.current = Some(index);
        self.clock.time = if self.clock.speed < 0.0 {
            clips[index].duration()
        } else {
            0.0
        };
        self.clock.playing = true;
        true
    }

    /// The clips it plays, where they are and the share of each.
    fn parts(&self) -> Vec<(usize, f32, f32)> {
        let Some(current) = self.current else {
            return Vec::new();
        };
        let fade = self.fade.as_ref();
        let left = fade.map_or(0.0, |fade| 1.0 - fade.elapsed / fade.seconds);
        let from = fade.and_then(|fade| fade.from.as_ref());
        // From a pose that stands still there is nothing to mix with.
        let left = if from.is_some() { left } else { 0.0 };
        let mut parts = vec![(current, self.clock.time, 1.0 - left)];
        parts.extend(from.map(|(clip, clock)| (*clip, clock.time, left)));
        parts
    }

    /// Another speed of the Animator.
    fn set_speed(&mut self, speed: f32) {
        // On its way back between the ends of a clip it stays on it.
        let back = self.clock.wrap == Wrap::PingPong && self.clock.speed < 0.0;
        let speed = speed * self.rate;
        self.clock.speed = if back { -speed.abs() } else { speed };
    }
}

/// A clip of its own on some of the bones.
struct Layer {
    settings: AnimatorLayer,
    mask: Vec<bool>,
    track: Track,
    /// Which bones its clips move, those of the mask only.
    moves: Vec<bool>,
    /// How much of its weight it has, where that goes and how fast.
    share: f32,
    wanted: f32,
    pace: f32,
    hold: bool,
    /// Where its clips begin, for what is added.
    begin: Track,
}

impl Layer {
    fn new(settings: AnimatorLayer, rig: &Rig) -> Self {
        let (mask, _) = rig.mask(&settings.bones);
        Self {
            moves: vec![false; mask.len()],
            mask,
            track: Track::new(rig),
            begin: Track::new(rig),
            settings,
            share: 0.0,
            wanted: 0.0,
            pace: 0.0,
            hold: false,
        }
    }

    fn restart(&mut self, animator: &AnimatorSettings, clips: &Clips) {
        self.track.begin(self.settings.clip, animator, clips);
        self.track.clock.looping = repeats(clips, self.settings.clip, self.settings.looping);
        self.track.clock.wrap = Wrap::Default;
        self.share = if self.settings.clip.is_some() {
            1.0
        } else {
            0.0
        };
        self.wanted = self.share;
        self.hold = false;
    }

    fn shown(&self) -> bool {
        self.share > 0.0 && self.settings.weight > 0.0 && self.track.current.is_some()
    }

    fn go(&mut self, wanted: f32, seconds: f32) {
        self.wanted = wanted;
        self.pace = 1.0 / seconds.max(1e-4);
        if seconds <= 0.0 {
            self.share = wanted;
        }
    }

    fn advance(&mut self, seconds: f32, clips: &Clips, tell: &mut dyn FnMut(usize, usize)) -> bool {
        if self.track.current.is_none() {
            return false;
        }
        let shown = self.settings.weight > 0.0;
        let mut changed = self
            .track
            .advance(seconds, clips, None, &mut |clip, event| {
                if shown {
                    tell(clip, event);
                }
            });
        if !self.track.clock.playing && !self.hold && self.wanted > 0.0 {
            // It is over: what is below comes back as it was left.
            let pace = self.pace.max(1.0 / MAX_ANIMATION_FADE);
            self.go(0.0, 1.0 / pace);
            changed = true;
        }
        if self.share != self.wanted {
            let step = self.pace * seconds;
            self.share += (self.wanted - self.share).clamp(-step, step);
            changed = true;
        }
        if self.share <= 0.0 && self.wanted <= 0.0 {
            self.track.current = None;
            self.track.fade = None;
            changed = true;
        }
        changed
    }

    fn evaluate(&mut self, rig: &Rig, clips: &Clips) {
        self.track.evaluate(rig, clips, None);
        let current = self.track.current;
        let left = self.track.fade.as_ref().and_then(|fade| Some(fade.from?.0));
        self.moves.fill(false);
        for clip in current.into_iter().chain(left) {
            for (moves, drives) in self.moves.iter_mut().zip(clips[clip].drives()) {
                *moves |= drives;
            }
        }
        for (moves, mask) in self.moves.iter_mut().zip(&self.mask) {
            *moves &= mask;
        }
        if self.settings.additive {
            // The same change from one clip to the next, each at its start.
            self.begin.current = current;
            self.begin.clock.time = 0.0;
            self.begin.fade = self.track.fade.as_ref().map(|fade| Fade {
                from: fade
                    .from
                    .map(|(clip, clock)| (clip, Clock { time: 0.0, ..clock })),
                elapsed: fade.elapsed,
                seconds: fade.seconds,
            });
            self.begin.evaluate(rig, clips, None);
        }
    }
}

struct Animator {
    root: u32,
    rig: Rig,
    /// Node id of each rig node.
    nodes: Vec<u32>,
    /// Where they were among the objects of the scene the last time.
    places: Vec<u32>,
    /// [`Self::local`] of each, while they are given to the scene.
    locals: Vec<Option<Mat4>>,
    clips: Vec<Arc<BoundClip>>,
    avatar: Option<Arc<Avatar>>,
    settings: AnimatorSettings,
    /// Scripts may have changed it.
    speed: f32,
    base: Track,
    /// Takes the place of `base` while [`Self::led`].
    machine: Option<Machine>,
    /// The controller has it; not while a timeline or a preview does.
    led: bool,
    /// It was stopped, and keeps the pose it has.
    still: bool,
    layers: Vec<Layer>,
    /// The pose with the layers, while there are any.
    mixed: Pose,
    /// The pose is another one than its objects were last given.
    changed: bool,
    /// An Animation beside an Animator: it has the bones that one leaves.
    under: bool,
    /// Events its clips passed.
    passed: Vec<AnimationEvent>,
    /// Its clips move the object.
    ways: Option<Ways>,
    /// Where they took it since it was asked for.
    gone: Way,
    /// What scripts hold its hands, feet and look at.
    holds: BTreeMap<Part, Hold>,
    /// The same as of the last tick, seen from its object.
    reaches: Vec<Reach>,
    /// Found when something is held first.
    body: Option<Body>,
    /// The pose with that.
    reached: Pose,
    /// By clip: the node of each of its values.
    values: Vec<Vec<Option<usize>>>,
    /// By clip: its channels that move no node, and which of `joined` they
    /// would.
    loose: Vec<Vec<(usize, usize)>>,
    /// The paths of these, and the objects that are there now.
    joined: Vec<(String, Option<u32>)>,
    unsought: bool,
}

impl Animator {
    fn find_places(&mut self, find: impl Fn(u32, usize) -> Option<usize>) {
        self.places.resize(self.nodes.len(), u32::MAX);
        for (place, node) in self.places.iter_mut().zip(&self.nodes) {
            *place = find(*node, *place as usize).map_or(u32::MAX, |at| at as u32);
        }
    }

    fn carriers(&self) -> Vec<usize> {
        axiom_animation::root_motion::carriers(
            &self.rig,
            self.settings.root_bone.as_deref(),
            self.avatar.as_deref(),
            &self.settings.weighted,
        )
    }

    fn restart(&mut self) {
        self.speed = self.settings.speed;
        self.holds.clear();
        self.reaches.clear();
        // Layers scripts made or changed are those of the start again.
        let same = self.layers.len() == self.settings.layers.len()
            && self
                .layers
                .iter()
                .zip(&self.settings.layers)
                .all(|(layer, settings)| layer.settings == *settings);
        if !same {
            let layers = self.settings.layers.iter().cloned();
            self.layers = layers.map(|layer| Layer::new(layer, &self.rig)).collect();
        }
        self.begin();
    }

    fn resume(&mut self) {
        let speed = self.speed;
        self.begin();
        self.set_speed(speed);
    }

    /// The clips of the start play from theirs.
    fn begin(&mut self) {
        self.led = self.machine.is_some();
        self.still = false;
        if let Some(machine) = &mut self.machine {
            machine.restart(&self.clips);
        }
        let first = self.settings.clip.min(self.clips.len().saturating_sub(1));
        let plays = self.settings.play_on_start && !self.clips.is_empty();
        self.base
            .begin(plays.then_some(first), &self.settings, &self.clips);
        for layer in &mut self.layers {
            layer.restart(&self.settings, &self.clips);
        }
        self.evaluate();
    }

    fn evaluate(&mut self) {
        self.changed = true;
        match self.machine.as_mut().filter(|_| self.led) {
            Some(machine) => {
                let ways = self.ways.as_ref();
                machine.evaluate(&self.rig, &self.clips, ways, &mut self.base.pose);
            }
            None => self
                .base
                .evaluate(&self.rig, &self.clips, self.ways.as_ref()),
        }
        let mut mixed = false;
        for layer in self.layers.iter_mut().filter(|layer| layer.shown()) {
            if !std::mem::replace(&mut mixed, true) {
                self.mixed.copy_from(&self.base.pose);
            }
            layer.evaluate(&self.rig, &self.clips);
            let amount = layer.share * layer.settings.weight;
            let (rig, pose, moves) = (&self.rig, &layer.track.pose, &layer.moves);
            if layer.settings.additive {
                self.mixed.add(rig, pose, &layer.begin.pose, moves, amount);
            } else {
                self.mixed.overlay(rig, pose, moves, amount);
            }
        }
        self.reach();
    }

    /// The pose without what is held.
    fn posed(&self) -> &Pose {
        match self.layers.iter().any(Layer::shown) {
            true => &self.mixed,
            false => &self.base.pose,
        }
    }

    fn reach(&mut self) {
        let Some(body) = self.body.as_ref().filter(|_| !self.reaches.is_empty()) else {
            return;
        };
        let mut pose = std::mem::take(&mut self.reached);
        pose.copy_from(self.posed());
        for reach in &self.reaches {
            body.reach(&self.rig, &mut pose, reach);
        }
        self.reached = pose;
    }

    /// The nodes the values of a clip belong to.
    fn bind_values(rig: &Rig, clip: &BoundClip) -> Vec<Option<usize>> {
        let values = clip.clip().values.iter();
        let find = |own: &axiom_animation::model::ValueChannel| match own.path.as_str() {
            "" => Some(0),
            path => rig.find_loose(path),
        };
        values.map(find).collect()
    }

    /// The last object on a path the Animator knows.
    fn above(&self, path: &str) -> usize {
        let mut path = path;
        while let Some((up, _)) = path.rsplit_once('/') {
            if let Some(node) = self.rig.find_loose(up) {
                return node;
            }
            path = up;
        }
        0
    }

    /// The channels of clips that move what the Animator did not know when it
    /// began, and where that is now, if it is there.
    fn bind_loose(&mut self) {
        self.loose.clear();
        let mut paths = Vec::new();
        for clip in &self.clips {
            let mut own = Vec::new();
            // A clip of other bones has its own way of finding these.
            let channels = clip.clip().channels.iter().enumerate();
            for (channel, one) in channels.filter(|_| !clip.retargeted()) {
                if one.path.is_empty() || self.rig.find_loose(&one.path).is_some() {
                    continue;
                }
                let known = paths.iter().position(|path| *path == one.path);
                let at = known.unwrap_or_else(|| {
                    paths.push(one.path.clone());
                    paths.len() - 1
                });
                own.push((channel, at));
            }
            self.loose.push(own);
        }
        self.joined = paths.into_iter().map(|path| (path, None)).collect();
        self.unsought = true;
    }

    /// Several clips at once, by their shares: what `sample` tells of a clip
    /// at a time, for the objects of a mask.
    #[allow(clippy::type_complexity)]
    fn gather<K: Ord>(
        &self,
        turns: impl Fn(&K) -> bool,
        counts: impl Fn(&Layer) -> bool,
        sample: impl Fn(usize, f32, Option<&[bool]>, &mut dyn FnMut(K, [f32; 4])),
    ) -> BTreeMap<K, ([f32; 4], f32)> {
        type Values<K> = BTreeMap<K, ([f32; 4], f32)>;
        // The same turn has two quaternions.
        let alike = |key: &K, with: &[f32; 4], mut value: [f32; 4]| {
            let along: f32 = with.iter().zip(&value).map(|(a, b)| a * b).sum();
            if turns(key) && along < 0.0 {
                value.iter_mut().for_each(|part| *part = -*part);
            }
            value
        };
        let mixed = |parts: &[(usize, f32, f32)], mask: Option<&[bool]>| {
            let mut found = Values::new();
            for &(clip, time, share) in parts.iter().filter(|(.., share)| *share > 0.0) {
                sample(clip, time, mask, &mut |key, value| {
                    let value = match found.get(&key) {
                        Some((sum, _)) => alike(&key, sum, value),
                        None => value,
                    };
                    let (sum, whole) = found.entry(key).or_insert(([0.0; 4], 0.0));
                    let pairs = sum.iter_mut().zip(value);
                    pairs.for_each(|(sum, value)| *sum += value * share);
                    *whole += share;
                });
            }
            found.retain(|_, (_, whole)| *whole > 0.0);
            for (sum, whole) in found.values_mut() {
                sum.iter_mut().for_each(|value| *value /= *whole);
            }
            found
        };
        let mut all = Values::new();
        let over = |all: &mut Values<K>, found: Values<K>, amount: f32| {
            for (key, (value, share)) in found {
                let share = share * amount;
                let value = match all.get(&key) {
                    Some((below, _)) => alike(&key, below, value),
                    None => value,
                };
                let below = all.entry(key).or_insert((value, 0.0));
                let whole = share + below.1 * (1.0 - share);
                if whole > 0.0 {
                    let own = share / whole;
                    let mix = below.0.iter_mut().zip(value);
                    mix.for_each(|(below, value)| *below += (value - *below) * own);
                    below.1 = whole;
                }
            }
        };
        match self.machine.as_ref().filter(|_| self.led) {
            Some(machine) => {
                for (parts, mask, amount) in machine.parts(&self.clips) {
                    over(&mut all, mixed(&parts, mask), amount);
                }
            }
            None => over(&mut all, mixed(&self.base.parts(), None), 1.0),
        }
        let layers = self.layers.iter().filter(|layer| layer.shown());
        for layer in layers.filter(|layer| counts(layer)) {
            let found = mixed(&layer.track.parts(), Some(&layer.mask));
            over(&mut all, found, layer.share * layer.settings.weight);
        }
        all
    }

    /// What clips say of objects besides their places: the value of each,
    /// and how much of it counts, 0 to 1.
    fn values(&self) -> BTreeMap<(Holder, ClipValue), ([f32; 4], f32)> {
        if self.values.iter().all(Vec::is_empty) {
            return BTreeMap::new();
        }
        self.gather(
            |_| false,
            |_| true,
            |clip, time, mask, tell| {
                let channels = self.clips[clip].clip().values.iter();
                for (channel, node) in channels.zip(&self.values[clip]) {
                    // One that joined later is of the part of the body the
                    // known object above it is of.
                    let near = || node.unwrap_or_else(|| self.above(&channel.path));
                    if mask.is_some_and(|mask| !mask[near()]) {
                        continue;
                    }
                    let holder = match node {
                        Some(node) => Holder::Node(*node),
                        None => Holder::Path(channel.path.clone()),
                    };
                    tell((holder, channel.property.clone()), channel.at(time));
                }
            },
        )
    }

    /// Where clips have the objects that joined later: by them, the property
    /// and how much of it counts.
    fn moves(&self) -> BTreeMap<(usize, Property), ([f32; 4], f32)> {
        if self.joined.iter().all(|(_, there)| there.is_none()) {
            return BTreeMap::new();
        }
        self.gather(
            |(_, property)| *property == Property::Rotation,
            // What is added to a pose has no pose of these to be added to.
            |layer| !layer.settings.additive,
            |clip, time, mask, tell| {
                for &(channel, at) in &self.loose[clip] {
                    let (path, there) = &self.joined[at];
                    if there.is_none() || mask.is_some_and(|mask| !mask[self.above(path)]) {
                        continue;
                    }
                    let channel = &self.clips[clip].clip().channels[channel];
                    let value = axiom_animation::model::sample(channel, time);
                    tell((at, channel.property), value);
                }
            },
        )
    }

    /// Look where the goals are now, by the places of the objects.
    fn aim(&mut self, world: &dyn Fn(u32) -> Option<Mat4>) {
        if self.holds.is_empty() && self.reaches.is_empty() {
            return;
        }
        let Some(root) = world(self.root) else {
            return;
        };
        let to_root = root.inverse();
        if !to_root.is_finite() {
            return;
        }
        let turned = root.to_scale_rotation_translation().1.inverse();
        let holds = self.holds.iter().filter_map(|(part, hold)| {
            let place = match hold.goal {
                Goal::At(place) => Place::At(to_root.transform_point3(place)),
                Goal::Object(node) => match self.nodes.iter().position(|own| *own == node) {
                    Some(own) => Place::Node(own),
                    None => Place::At(to_root.transform_point3(world(node)?.w_axis.truncate())),
                },
            };
            Some(Reach {
                part: *part,
                place,
                turn: hold.turn.map(|turn| turned * turn),
                weight: hold.weight,
            })
        });
        let mut reaches: Vec<Reach> = holds.collect();
        // What hangs on another hand comes after that hand.
        reaches.sort_by_key(|reach| matches!(reach.place, Place::Node(_)));
        if reaches != self.reaches {
            self.reaches = reaches;
            self.changed = true;
            self.reach();
        }
    }

    /// The local matrix of a rig node, when something moves it.
    fn local(&self, rig: usize) -> Option<Mat4> {
        let mut layers = self.layers.iter().filter(|layer| layer.shown());
        let held = !self.reaches.is_empty();
        let pose = if held { &self.reached } else { self.posed() };
        let moves =
            held || self.led || self.base.current.is_some() || layers.any(|layer| layer.moves[rig]);
        pose.local(rig).filter(|_| moves)
    }

    /// Whether a clip that plays has keys for a rig node.
    fn drives(&self, rig: usize) -> bool {
        let clip = self.base.current.and_then(|at| self.clips.get(at));
        let mut layers = self.layers.iter().filter(|layer| layer.shown());
        if let Some(machine) = self.machine.as_ref().filter(|_| self.led) {
            return machine.drives(rig) || layers.any(|layer| layer.moves[rig]);
        }
        clip.is_some_and(|clip| clip.drives()[rig]) || layers.any(|layer| layer.moves[rig])
    }

    fn plays(&self) -> bool {
        self.led
            || !self.reaches.is_empty()
            || self.base.current.is_some()
            || self.layers.iter().any(Layer::shown)
    }

    fn advance(&mut self, seconds: f32) {
        let (root, passed) = (self.root, &mut self.passed);
        let mut told = |layer: Option<&str>, clip: usize, event: usize| {
            let clip = &self.clips[clip];
            passed.push(AnimationEvent {
                node: root,
                clip: clip.name().to_owned(),
                layer: layer.map(str::to_owned),
                event: clip.clip().events[event].clone(),
            });
        };
        let mut way = Way::default();
        let ways = self.ways.as_mut().map(|ways| (&self.rig, ways, &mut way));
        let mut changed = match self.machine.as_mut().filter(|_| self.led) {
            Some(_) if self.still => false,
            Some(machine) => machine.advance(seconds, self.speed, &self.clips, ways, &mut told),
            None => self
                .base
                .advance(seconds, &self.clips, ways, &mut |clip, event| {
                    told(None, clip, event)
                }),
        };
        self.gone = self.gone.then(way);
        for layer in &mut self.layers {
            let name = layer.settings.name.clone();
            changed |= layer.advance(seconds, &self.clips, &mut |clip, event| {
                told(Some(&name), clip, event)
            });
        }
        if changed {
            self.evaluate();
        }
    }

    fn play(&mut self, index: usize, restart: bool, fade: f32) {
        if self.base.play(index, restart, fade, &self.clips) {
            self.base.clock.looping = repeats(&self.clips, Some(index), self.settings.looping);
            self.evaluate();
        }
    }

    /// A clip by its name or its file, with or without the extension.
    fn find(&self, name: &str) -> Option<usize> {
        let named = self.clips.iter().position(|clip| clip.name() == name);
        named.or_else(|| {
            let paths = self.settings.clips.iter();
            let same = |path: &String| path == name || path.strip_suffix(".aanim") == Some(name);
            paths.take(self.clips.len()).position(same)
        })
    }

    /// Go to a state of the controller, when it has the layer. None: the
    /// layer is not one of its.
    fn go(&mut self, play: &Play) -> Option<bool> {
        let machine = self.machine.as_mut()?;
        let layer = play.layer.as_deref();
        if layer.is_some_and(|layer| !machine.has_layer(layer)) {
            return None;
        }
        (self.led, self.still) = (true, false);
        let to = (layer, play.clip.as_str());
        let there = machine.play(to, play.fade, play.restart, play.time, &self.clips);
        self.evaluate();
        Some(there)
    }

    fn play_with(&mut self, play: &Play) -> bool {
        if let Some(there) = self.go(play) {
            return there;
        }
        let Some(index) = self.find(&play.clip) else {
            return false;
        };
        let fade = play.fade.clamp(0.0, MAX_ANIMATION_FADE);
        let speed = play.speed.clamp(-MAX_ANIMATION_SPEED, MAX_ANIMATION_SPEED);
        let looping;
        let stays = play.layer.is_none() || play.hold;
        let track = match &play.layer {
            None => {
                looping = self.settings.looping;
                &mut self.base
            }
            Some(name) => {
                let mut layers = self.layers.iter_mut();
                let Some(layer) = layers.find(|layer| layer.settings.name == *name) else {
                    return false;
                };
                looping = layer.settings.looping;
                layer.hold = play.hold;
                layer.go(1.0, fade);
                &mut layer.track
            }
        };
        // A layer that did nothing has nothing to go over from.
        let within = if track.current.is_some() { fade } else { 0.0 };
        // The clip of a layer goes when it has ended, unless it is held.
        track.ended &= stays;
        track.rate = speed;
        let clock = &mut track.clock;
        clock.speed = self.speed * speed;
        let looping = play
            .looping
            .unwrap_or_else(|| repeats(&self.clips, Some(index), looping));
        // One that has ended and is to repeat now goes on.
        track.ended &= !looping;
        let begins = track.play(index, play.restart, within, &self.clips);
        track.clock.looping = looping;
        if let Some(time) = play.time.filter(|time| begins && time.is_finite()) {
            track.clock.time = time.clamp(0.0, self.clips[index].duration());
        }
        self.evaluate();
        true
    }

    /// Make a layer, or change one.
    fn set_layer(&mut self, settings: AnimatorLayer) -> Result<()> {
        settings.validate()?;
        if let Some(machine) = &mut self.machine {
            if machine.has_layer(&settings.name) {
                // The rest of it is said by the controller.
                machine.set_weight(&settings.name, settings.weight);
                self.evaluate();
                return Ok(());
            }
        }
        let (_, unknown) = self.rig.mask(&settings.bones);
        if let Some(name) = unknown.first() {
            return Err(Error(format!("the Animator has no bone {name}")));
        }
        let mut layers = self.layers.iter_mut();
        match layers.find(|layer| layer.settings.name == settings.name) {
            Some(layer) => {
                if layer.settings.bones != settings.bones {
                    layer.mask = self.rig.mask(&settings.bones).0;
                }
                layer.settings = settings;
            }
            None => {
                check_layers(self.layers.len() + 1)?;
                self.layers.push(Layer::new(settings, &self.rig));
            }
        }
        self.evaluate();
        Ok(())
    }

    fn set_speed(&mut self, speed: f32) {
        self.speed = speed;
        self.base.set_speed(speed);
        for layer in &mut self.layers {
            layer.track.set_speed(speed);
        }
    }

    fn play_named(&mut self, name: &str, fade: f32) -> bool {
        if let Some(there) = self.go(&Play::new(name.to_owned(), fade)) {
            return there;
        }
        let index = self.find(name);
        if let Some(index) = index {
            self.play(index, false, fade.clamp(0.0, MAX_ANIMATION_FADE));
        }
        index.is_some()
    }

    fn status(&self) -> AnimatorStatus {
        let machine = self.machine.as_ref().filter(|_| self.led);
        if let Some(now) = machine.and_then(|machine| machine.now(None)) {
            let clip = now.clip.map(|clip| &self.clips[clip]);
            return AnimatorStatus {
                clip: clip.map(|clip| clip.name().to_owned()),
                state: Some(now.state.to_owned()),
                time: now.time,
                duration: now.duration,
                playing: now.playing,
                fading: now.fading,
                missing: clip.map_or(0, |clip| clip.missing()),
                retargeted: clip.is_some_and(|clip| clip.retargeted()),
            };
        }
        let track = &self.base;
        let clip = track.current.and_then(|index| self.clips.get(index));
        AnimatorStatus {
            state: None,
            clip: clip.map(|clip| clip.name().to_owned()),
            time: track.clock.time,
            duration: clip.map_or(0.0, |clip| clip.duration()),
            playing: track.clock.playing && clip.is_some(),
            fading: track.fade.is_some(),
            missing: clip.map_or(0, |clip| clip.missing()),
            retargeted: clip.is_some_and(|clip| clip.retargeted()),
        }
    }

    fn layer_status(&self, name: &str) -> Option<LayerStatus> {
        let machine = self.machine.as_ref();
        if let Some(weight) = machine.and_then(|machine| machine.weight(name)) {
            let now = machine.and_then(|machine| machine.now(Some(name)));
            let clip = now.as_ref().and_then(|now| now.clip);
            return Some(LayerStatus {
                clip: clip.map(|clip| self.clips[clip].name().to_owned()),
                state: now.as_ref().map(|now| now.state.to_owned()),
                time: now.as_ref().map_or(0.0, |now| now.time),
                duration: now.as_ref().map_or(0.0, |now| now.duration),
                playing: now.is_some_and(|now| now.playing),
                weight,
                share: 1.0,
            });
        }
        let mut layers = self.layers.iter();
        let layer = layers.find(|layer| layer.settings.name == name)?;
        let clip = layer.track.current.and_then(|index| self.clips.get(index));
        Some(LayerStatus {
            state: None,
            clip: clip.map(|clip| clip.name().to_owned()),
            time: layer.track.clock.time,
            duration: clip.map_or(0.0, |clip| clip.duration()),
            playing: layer.track.clock.playing && clip.is_some(),
            weight: layer.settings.weight,
            share: layer.share,
        })
    }
}

/// The objects an Animator on `root` moves, as a rig, and the id of each of
/// its nodes. It stops at objects of `others`, which have their own.
pub fn rig(document: &Document, root: u32, others: &BTreeSet<u32>) -> Result<(Rig, Vec<u32>)> {
    let mut children: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
    let mut start = None;
    for (position, node) in document.nodes.iter().enumerate() {
        if node.id == root {
            start = Some(position);
        }
        if let Some(parent) = node.parent {
            children.entry(parent).or_default().push(position);
        }
    }
    let start = start.ok_or_else(|| Error("Animator on an unknown object".into()))?;
    rig_under(document, start, &children, |id| others.contains(&id))
}

fn rig_under(
    document: &Document,
    start: usize,
    children: &BTreeMap<u32, Vec<usize>>,
    other: impl Fn(u32) -> bool,
) -> Result<(Rig, Vec<u32>)> {
    let mut nodes = vec![document.nodes[start].id];
    let mut rig = vec![RigNode {
        name: document.nodes[start].name.clone(),
        parent: None,
        translation: glam::Vec3::ZERO,
        rotation: glam::Quat::IDENTITY,
        scale: glam::Vec3::ONE,
    }];
    // Breadth first: parents always precede their children.
    let mut cursor = 0;
    while cursor < nodes.len() {
        let parent = nodes[cursor];
        if cursor == 0 || !other(parent) {
            for &child in children.get(&parent).map(Vec::as_slice).unwrap_or(&[]) {
                let node = &document.nodes[child];
                let (scale, rotation, translation) =
                    node.transform.matrix()?.to_scale_rotation_translation();
                rig.push(RigNode {
                    name: node.name.clone(),
                    parent: Some(cursor),
                    translation,
                    rotation,
                    scale,
                });
                nodes.push(node.id);
            }
        }
        cursor += 1;
    }
    Ok((Rig::new(rig)?, nodes))
}

/// Whose value a clip changes: one of the objects the Animator began with, or
/// the path of another.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Holder {
    Node(usize),
    Path(String),
}

/// Where a clip has an object that came under the Animator later.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClipMove {
    pub node: u32,
    /// How far under the Animator.
    pub depth: usize,
    pub property: Property,
    /// In its parent.
    pub to: [f32; 4],
    /// How much of it counts, 0 to 1.
    pub share: f32,
}

/// What clips say of an object besides its place.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipChange {
    /// The object with the Animator.
    pub animator: u32,
    /// The object; else the path under the Animator's of one it did not know
    /// when it began.
    pub holder: std::result::Result<u32, String>,
    pub value: ClipValue,
    pub to: [f32; 4],
    /// How much of it counts, 0 to 1.
    pub share: f32,
}

/// The Animators of a scene, built once for a fixed hierarchy.
#[derive(Default)]
pub struct SceneAnimators {
    animators: Vec<Animator>,
    /// Animated (non-root) node → (animator, rig node).
    lookup: BTreeMap<u32, (usize, usize)>,
    /// The same of the Animations beside an Animator.
    under: BTreeMap<u32, (usize, usize)>,
    /// Some objects have no Animator any more.
    lost: bool,
    /// Clips whose movements were not all carried over, told once each.
    notes: Vec<String>,
    noted: BTreeSet<String>,
}

/// What of a clip a character does not do, in words.
fn dropped(clip: &BoundClip) -> Option<String> {
    const NAMED: usize = 8;
    let (reason, bones) = clip.dropped()?;
    let of = |property: Property| {
        let bones = bones.iter().filter(|(_, what)| *what == property);
        let names: Vec<&str> = bones.map(|(bone, _)| bone.as_str()).collect();
        match names.len() {
            0 => "—".to_owned(),
            count if count > NAMED => {
                format!("{} + {}", names[..NAMED].join(", "), count - NAMED)
            }
            _ => names.join(", "),
        }
    };
    Some(format!(
        "the clip {} {reason} and is carried over to the bones of this one. Left out: shifts of {}; turns of {}; sizes of {}. To play it as it is, make the avatar of the model Generic",
        clip.name(),
        of(Property::Translation),
        of(Property::Rotation),
        of(Property::Scale),
    ))
}

impl SceneAnimators {
    /// `clips` holds the loaded clip of every path the components name.
    /// An Animator's hierarchy stops at objects with their own Animator.
    pub fn new(
        document: &Document,
        components: &BTreeMap<u32, AnimatorSettings>,
        clips: &BTreeMap<String, Arc<ModelClip>>,
    ) -> Result<Self> {
        Self::with_avatars(document, components, clips, &BTreeMap::new())
    }

    /// [`Self::new`] with the avatars the components name.
    pub fn with_avatars(
        document: &Document,
        components: &BTreeMap<u32, AnimatorSettings>,
        clips: &BTreeMap<String, Arc<ModelClip>>,
        avatars: &BTreeMap<String, Arc<Avatar>>,
    ) -> Result<Self> {
        Self::with_animations(document, components, &BTreeMap::new(), clips, avatars)
    }

    /// [`Self::with_avatars`] and the Animations of the scene. An object may
    /// have both: its Animator goes first.
    pub fn with_animations(
        document: &Document,
        components: &BTreeMap<u32, AnimatorSettings>,
        animations: &BTreeMap<u32, AnimatorSettings>,
        clips: &BTreeMap<String, Arc<ModelClip>>,
        avatars: &BTreeMap<String, Arc<Avatar>>,
    ) -> Result<Self> {
        for (title, all) in [("Animators", components), ("Animations", animations)] {
            let count = crate::limits::of_the_scene(all.keys());
            crate::limits::check(title, MAX_ANIMATORS, count)?;
        }
        let mut children: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
        let mut index = BTreeMap::new();
        for (position, node) in document.nodes.iter().enumerate() {
            index.insert(node.id, position);
            if let Some(parent) = node.parent {
                children.entry(parent).or_default().push(position);
            }
        }
        let mut result = Self::default();
        for (&root, settings) in components.iter().chain(animations) {
            settings.validate()?;
            let &start = index
                .get(&root)
                .ok_or_else(|| Error("Animator on an unknown object".into()))?;
            let (rig, nodes) = rig_under(document, start, &children, |id| {
                components.contains_key(&id) || animations.contains_key(&id)
            })?;
            // Copies of one object, like the instances of a prefab, have the
            // same bones under the same names.
            let same = result.animators.last().filter(|last| {
                last.settings.clips == settings.clips
                    && last.settings.avatar == settings.avatar
                    && last.rig == rig
            });
            let avatar = match &settings.avatar {
                Some(path) => {
                    let avatar = avatars.get(path).cloned();
                    Some(avatar.ok_or_else(|| Error(format!("the avatar {path} is not loaded")))?)
                }
                None => None,
            };
            let bound = match same {
                Some(last) => last.clips.clone(),
                None => settings
                    .clips
                    .iter()
                    .map(|path| {
                        let clip = clips
                            .get(path)
                            .ok_or_else(|| Error(format!("animation clip {path} is not loaded")))?;
                        clip.validate()?;
                        let clip = BoundClip::bind_avatar(clip.clone(), &rig, avatar.as_deref());
                        result.note(&clip);
                        Ok(Arc::new(clip))
                    })
                    .collect::<Result<Vec<_>>>()?,
            };
            let number = result.animators.len();
            // Animators come first.
            let under = number >= components.len() && components.contains_key(&root);
            let lookup = match under {
                true => &mut result.under,
                false => &mut result.lookup,
            };
            for (rig_index, &node) in nodes.iter().enumerate().skip(1) {
                lookup.insert(node, (number, rig_index));
            }
            let base = Track::new(&rig);
            let reached = base.pose.clone();
            let mut animator = Animator {
                root,
                places: Vec::new(),
                locals: Vec::new(),
                nodes,
                clips: bound,
                avatar,
                settings: settings.clone(),
                speed: settings.speed,
                layers: Vec::new(),
                mixed: base.pose.clone(),
                base,
                machine: None,
                led: false,
                still: false,
                rig,
                changed: true,
                under,
                passed: Vec::new(),
                ways: None,
                gone: Way::default(),
                holds: BTreeMap::new(),
                reaches: Vec::new(),
                body: None,
                reached,
                values: Vec::new(),
                loose: Vec::new(),
                joined: Vec::new(),
                unsought: true,
            };
            let clips = animator.clips.iter();
            animator.values = clips
                .map(|clip| Animator::bind_values(&animator.rig, clip))
                .collect();
            animator.bind_loose();
            if let Some(bone) = settings.root_bone.as_ref().filter(|_| settings.root_motion) {
                if axiom_animation::root_motion::bone(&animator.rig, bone).is_none() {
                    result.tell(format!(
                        "the Animator has no root bone {bone}: the one that carries the body is taken"
                    ));
                }
            }
            animator.ways = settings
                .root_motion
                .then(|| Ways::new(&animator.rig, &animator.clips, animator.carriers()));
            if let Some(graph) = &settings.graph {
                let find = |name: &str| animator.find(name);
                let machine = Machine::new(graph, &animator.rig, settings.looping, find);
                let missing = machine.missing();
                if !missing.is_empty() {
                    let path = settings.controller.as_deref().unwrap_or_default();
                    let names = missing.join(", ");
                    result.tell(format!(
                        "the controller {path} plays clips the Animator does not have: {names}"
                    ));
                }
                animator.machine = Some(machine);
            }
            animator.restart();
            result.animators.push(animator);
        }
        Ok(result)
    }

    pub fn is_empty(&self) -> bool {
        self.animators.is_empty()
    }

    /// Take the Animators of other objects in.
    pub fn absorb(&mut self, other: Self) {
        let first = self.animators.len();
        let nodes = other.lookup.into_iter();
        self.lookup
            .extend(nodes.map(|(node, (animator, rig))| (node, (animator + first, rig))));
        let nodes = other.under.into_iter();
        self.under
            .extend(nodes.map(|(node, (animator, rig))| (node, (animator + first, rig))));
        let mut others = other.animators;
        others
            .iter_mut()
            .for_each(|animator| animator.changed = true);
        self.animators.append(&mut others);
        other.notes.into_iter().for_each(|note| self.tell(note));
    }

    fn note(&mut self, clip: &BoundClip) {
        if let Some(note) = dropped(clip) {
            self.tell(note);
        }
    }

    fn tell(&mut self, note: String) {
        if self.noted.insert(note.clone()) {
            self.notes.push(note);
        }
    }

    /// What is to be told about clips since the last time.
    pub(crate) fn take_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notes)
    }

    /// Take out those of the objects `mine` accepts.
    pub fn split(&mut self, mine: impl Fn(u32) -> bool) -> Self {
        fn lookup(animators: &[Animator], under: bool) -> BTreeMap<u32, (usize, usize)> {
            let mut out = BTreeMap::new();
            let all = animators.iter().enumerate();
            for (number, animator) in all.filter(|(_, own)| own.under == under) {
                for (rig, &node) in animator.nodes.iter().enumerate().skip(1) {
                    out.insert(node, (number, rig));
                }
            }
            out
        }
        let all = std::mem::take(&mut self.animators).into_iter();
        let (out, kept): (Vec<_>, Vec<_>) = all.partition(|animator| mine(animator.root));
        self.lookup = lookup(&kept, false);
        self.under = lookup(&kept, true);
        self.animators = kept;
        self.lost |= !out.is_empty();
        Self {
            lookup: lookup(&out, false),
            under: lookup(&out, true),
            animators: out,
            ..Self::default()
        }
    }

    pub fn roots(&self) -> impl Iterator<Item = u32> + '_ {
        self.animators.iter().map(|animator| animator.root)
    }

    /// Back to each Animator's start state.
    pub fn restart(&mut self) {
        for animator in &mut self.animators {
            animator.restart();
        }
    }

    /// Back to the start for the Animators `filter` accepts (their objects
    /// were switched on or spawned).
    pub fn restart_where(&mut self, filter: impl Fn(u32) -> bool) {
        for animator in &mut self.animators {
            if filter(animator.root) {
                animator.restart();
            }
        }
    }

    /// Begin again after the objects were switched off, with the layers and
    /// the speed scripts gave them: their `start` does not run again.
    pub fn resume_where(&mut self, filter: impl Fn(u32) -> bool) {
        for animator in &mut self.animators {
            if filter(animator.root) {
                animator.resume();
            }
        }
    }

    /// Advance the Animators `filter` accepts by `seconds`.
    pub fn advance_where(&mut self, seconds: f32, filter: impl Fn(u32) -> bool) {
        let playing = self.animators.iter_mut();
        let mut playing: Vec<_> = playing.filter(|own| filter(own.root)).collect();
        // Poses do not depend on each other. For a few the other cores are
        // not worth waking.
        if playing.len() < 16 {
            playing.iter_mut().for_each(|own| own.advance(seconds));
        } else {
            let all = playing.par_iter_mut().with_min_len(4);
            all.for_each(|own| own.advance(seconds));
        }
    }

    pub fn advance(&mut self, seconds: f32) {
        self.advance_where(seconds, |_| true);
    }

    /// What the clips say of objects now besides their places.
    pub fn clip_values(&self) -> Vec<ClipChange> {
        let mut all = Vec::new();
        for animator in &self.animators {
            let values = animator.values().into_iter();
            all.extend(values.map(|((holder, value), (to, share))| {
                let holder = match holder {
                    Holder::Node(node) => Ok(animator.nodes[node]),
                    Holder::Path(path) => Err(path),
                };
                ClipChange {
                    animator: animator.root,
                    holder,
                    value,
                    to,
                    share,
                }
            }));
        }
        all
    }

    /// Look for objects that joined later where the clips have some; `moved`:
    /// objects came, went or have other parents and names since.
    pub fn seek_joined(&mut self, moved: bool, find: impl Fn(u32, &str) -> Option<u32>) {
        for animator in &mut self.animators {
            if !moved && !std::mem::take(&mut animator.unsought) {
                continue;
            }
            animator.unsought = false;
            for (path, there) in &mut animator.joined {
                *there = find(animator.root, path);
            }
        }
    }

    /// Where clips have the objects that joined later: parents before their
    /// children.
    pub fn clip_moves(&self) -> Vec<ClipMove> {
        let mut all = Vec::new();
        for animator in &self.animators {
            let from = all.len();
            let moves = animator.moves().into_iter();
            all.extend(moves.filter_map(|((at, property), (to, share))| {
                Some(ClipMove {
                    node: animator.joined[at].1?,
                    depth: animator.joined[at].0.split('/').count(),
                    property,
                    to,
                    share,
                })
            }));
            all[from..].sort_by_key(|own| (own.depth, own.node));
        }
        all
    }

    /// Where clips took the objects of their Animators since the last time.
    pub(crate) fn take_ways(&mut self) -> Vec<(u32, Way)> {
        let all = self.animators.iter_mut().filter(|own| own.ways.is_some());
        let ways = all.map(|animator| (animator.root, std::mem::take(&mut animator.gone)));
        ways.filter(|(_, way)| !way.is_none()).collect()
    }

    /// Events passed since the last time.
    pub(crate) fn take_passed(&mut self) -> Vec<AnimationEvent> {
        let all = self.animators.iter_mut();
        all.flat_map(|animator| std::mem::take(&mut animator.passed))
            .collect()
    }

    fn owner(&self, node: u32) -> Option<usize> {
        self.animators
            .iter()
            .position(|animator| animator.root == node)
            .or_else(|| self.lookup.get(&node).map(|&(animator, _)| animator))
    }

    /// The Animation beside an Animator.
    fn beside(&self, owner: usize) -> Option<usize> {
        if self.under.is_empty() {
            return None;
        }
        let root = self.animators[owner].root;
        let mut all = self.animators.iter();
        all.position(|own| own.under && own.root == root)
            .filter(|at| *at != owner)
    }

    /// Apply a script request to the Animator on `node` (or the one whose
    /// hierarchy holds it), or to the Animation beside it when it has no
    /// such clip. Returns false for an unknown clip or object.
    pub fn apply(&mut self, request: &AnimationRequest) -> bool {
        let Some(owner) = self.owner(request.node) else {
            return false;
        };
        let beside = self.beside(owner);
        let done = self.apply_to(owner, request);
        match beside {
            Some(beside) if !done || request.action == AnimationAction::Stop => {
                self.apply_to(beside, request) || done
            }
            _ => done,
        }
    }

    fn apply_to(&mut self, owner: usize, request: &AnimationRequest) -> bool {
        let animator = &mut self.animators[owner];
        match &request.action {
            AnimationAction::Play(name) => animator.play_named(name, 0.0),
            AnimationAction::CrossFade(name, seconds) => animator.play_named(name, *seconds),
            AnimationAction::With(play) => animator.play_with(play),
            AnimationAction::Stop => {
                // It keeps the pose it has, between two clips too.
                animator.base.clock.playing = false;
                animator.base.ended = false;
                animator.base.fade = None;
                animator.still = true;
                true
            }
            AnimationAction::StopLayer(name, seconds) => {
                let mut layers = animator.layers.iter_mut();
                let Some(layer) = layers.find(|layer| layer.settings.name == *name) else {
                    return false;
                };
                layer.go(0.0, seconds.clamp(0.0, MAX_ANIMATION_FADE));
                if layer.share <= 0.0 {
                    layer.track.current = None;
                    animator.evaluate();
                }
                true
            }
        }
    }

    /// Play clip `index` of the Animator on `root` from its start (editor
    /// preview), or stop it (None).
    pub fn preview(&mut self, root: u32, clip: Option<usize>) -> Result<()> {
        let animator = self
            .animators
            .iter_mut()
            .find(|animator| animator.root == root)
            .ok_or_else(|| Error("the object has no Animator".into()))?;
        match clip {
            Some(index) if index < animator.clips.len() => {
                animator.led = false;
                animator.play(index, true, 0.0);
            }
            Some(_) => return Err(Error("unknown animation clip".into())),
            None => animator.restart(),
        }
        Ok(())
    }

    /// Pose the Animator on `root` (or the one whose hierarchy holds it)
    /// with clip `name` at `time` seconds, paused (Timeline Animation
    /// tracks). False for an unknown object or clip.
    pub fn drive(&mut self, node: u32, name: &str, time: f32) -> bool {
        let Some(owner) = self.owner(node) else {
            return false;
        };
        let known = |at: &usize| self.animators[*at].find(name).is_some();
        let Some(owner) = Some(owner).filter(known).or_else(|| self.beside(owner)) else {
            return false;
        };
        let animator = &mut self.animators[owner];
        let Some(index) = animator.find(name) else {
            return false;
        };
        let duration = animator.clips[index].duration();
        animator.led = false;
        animator.base.current = Some(index);
        animator.base.ended = false;
        animator.base.fade = None;
        animator.base.clock.playing = false;
        animator.base.clock.time = if time.is_finite() {
            time.clamp(0.0, duration)
        } else {
            0.0
        };
        animator.evaluate();
        true
    }

    /// Jump the Animator on `root` to `time` seconds of its clip.
    pub fn seek(&mut self, root: u32, time: f32) {
        if let Some(animator) = self
            .animators
            .iter_mut()
            .find(|animator| animator.root == root)
        {
            animator.base.fade = None;
            let duration = animator
                .base
                .current
                .and_then(|index| animator.clips.get(index))
                .map_or(0.0, |clip| clip.duration());
            animator.base.clock.time = if time.is_finite() {
                time.clamp(0.0, duration)
            } else {
                0.0
            };
            animator.evaluate();
        }
    }

    /// Names of the clips the Animator of `node` has, and of the Animation
    /// beside it.
    pub fn clip_names(&self, node: u32) -> Vec<String> {
        let Some(owner) = self.owner(node) else {
            return Vec::new();
        };
        let both = [Some(owner), self.beside(owner)].into_iter().flatten();
        let both = both.map(|at| &self.animators[at]);
        both.flat_map(|animator| match &animator.machine {
            Some(machine) => machine.states(),
            None => {
                let clips = animator.clips.iter();
                clips.map(|clip| clip.name().to_owned()).collect()
            }
        })
        .collect()
    }

    fn machine(&self, node: u32) -> Option<&Machine> {
        self.animators[self.owner(node)?].machine.as_ref()
    }

    /// The parameters of the controller of `node`; None: it has none.
    /// The layer of the controller that has this state, when the first one
    /// has not.
    pub fn layer_of_state(&self, node: u32, state: &str) -> Option<&str> {
        self.machine(node)?.layer_of(state)
    }

    pub fn parameters(&self, node: u32) -> Option<Vec<String>> {
        self.machine(node).map(Machine::parameters)
    }

    pub fn parameter(&self, node: u32, name: &str) -> Option<(ParameterKind, f32)> {
        self.machine(node)?.get(name)
    }

    /// Set a parameter of the controller; false: there is none.
    pub fn set_parameter(&mut self, node: u32, name: &str, value: f32) -> bool {
        let owner = self.owner(node);
        let machine = owner.and_then(|owner| self.animators[owner].machine.as_mut());
        machine.is_some_and(|machine| machine.set(name, value))
    }

    /// Hold a part of the body of `node` somewhere, or let it go (None).
    pub fn hold(&mut self, node: u32, part: Part, hold: Option<Hold>) -> Result<()> {
        let animator = self.of(node)?;
        let Some(hold) = hold else {
            animator.holds.remove(&part);
            return Ok(());
        };
        let (rig, avatar) = (&animator.rig, animator.avatar.as_deref());
        let body = animator.body.get_or_insert_with(|| Body::of(rig, avatar));
        if !body.has(part) {
            let mut names = Part::NAMES.iter();
            let name = names.find(|(_, own)| *own == part).map_or("", |own| own.0);
            return Err(Error(format!(
                "the bones of {name} were not found: name them in the avatar of the model"
            )));
        }
        animator.holds.insert(part, hold);
        Ok(())
    }

    /// Bring what is held to where its goals are now.
    pub(crate) fn aim(&mut self, world: &dyn Fn(u32) -> Option<Mat4>) {
        self.animators
            .iter_mut()
            .for_each(|animator| animator.aim(world));
    }

    pub(crate) fn holds(&self) -> bool {
        let mut all = self.animators.iter();
        all.any(|animator| !animator.holds.is_empty() || !animator.reaches.is_empty())
    }

    /// What the controller of `node` does, for its window.
    pub fn machine_view(&self, node: u32) -> Option<MachineView> {
        self.machine(node).map(Machine::view)
    }

    /// What the Animator of `node` does, or of the object above it that
    /// moves it.
    pub fn status_of(&self, node: u32) -> Option<AnimatorStatus> {
        Some(self.animators[self.owner(node)?].status())
    }

    /// Whether an Animator moves this object or has its place.
    pub fn moves(&self, node: u32) -> bool {
        self.owner(node).is_some()
    }

    /// Make a layer of the Animator of `node`, or change one it has.
    /// `change` gets the layer as it is, or a new one of that name.
    pub fn set_layer(
        &mut self,
        node: u32,
        name: &str,
        change: impl FnOnce(&mut AnimatorLayer) -> Result<()>,
    ) -> Result<()> {
        let animator = self.of(node)?;
        let layers = animator.layers.iter().map(|layer| &layer.settings);
        let known = layers.clone().find(|layer| layer.name == name).cloned();
        let mut layer = known.unwrap_or_else(|| AnimatorLayer {
            name: name.to_owned(),
            ..Default::default()
        });
        change(&mut layer)?;
        animator.set_layer(layer)
    }

    fn of(&mut self, node: u32) -> Result<&mut Animator> {
        let owner = self
            .owner(node)
            .ok_or_else(|| Error("the object has no Animator".into()))?;
        Ok(&mut self.animators[owner])
    }

    pub fn layer_status(&self, node: u32, name: &str) -> Option<LayerStatus> {
        self.animators[self.owner(node)?].layer_status(name)
    }

    /// How fast the Animator of `node` goes.
    pub fn speed(&self, node: u32) -> Option<f32> {
        Some(self.animators[self.owner(node)?].speed)
    }

    pub fn set_speed(&mut self, node: u32, speed: f32) -> Result<()> {
        self.of(node)?.set_speed(speed);
        Ok(())
    }

    /// Whether the Animator of `node` has the clip of a file.
    pub fn has_clip(&self, node: u32, path: &str) -> bool {
        let owner = self.owner(node).map(|owner| &self.animators[owner]);
        owner.is_some_and(|animator| animator.settings.clips.iter().any(|own| own == path))
    }

    /// Bytes of all clips there are, and of `more` if it is none of them.
    pub(crate) fn clip_bytes(&self, more: &Arc<ModelClip>) -> usize {
        let clips = self.animators.iter().flat_map(|animator| &animator.clips);
        let mut known: BTreeMap<*const ModelClip, usize> = clips
            .map(|clip| (Arc::as_ptr(clip.clip()), clip.clip().payload_bytes()))
            .collect();
        known.insert(Arc::as_ptr(more), more.payload_bytes());
        known.values().sum()
    }

    /// Take another state of a clip for the one of the file `path`: what
    /// plays it goes on from where it is.
    pub fn replace_clip(&mut self, path: &str, clip: &Arc<ModelClip>) {
        let mut last: Option<(Rig, Option<String>, Arc<BoundClip>)> = None;
        for animator in &mut self.animators {
            let places = animator.settings.clips.iter().enumerate();
            let places: Vec<usize> = places
                .filter(|(_, own)| *own == path)
                .map(|(place, _)| place)
                .collect();
            if places.is_empty() {
                continue;
            }
            let same = last.as_ref().filter(|(rig, avatar, _)| {
                *rig == animator.rig && *avatar == animator.settings.avatar
            });
            let bound = match same {
                Some((.., bound)) => bound.clone(),
                None => {
                    let avatar = animator.avatar.as_deref();
                    let bound = BoundClip::bind_avatar(clip.clone(), &animator.rig, avatar);
                    let bound = Arc::new(bound);
                    let avatar = animator.settings.avatar.clone();
                    last = Some((animator.rig.clone(), avatar, bound.clone()));
                    bound
                }
            };
            for place in places {
                let before = std::mem::replace(&mut animator.clips[place], bound.clone());
                if before.clip().looping == clip.looping {
                    continue;
                }
                let layers = animator.layers.iter_mut();
                let layers = layers.map(|layer| (&mut layer.track, layer.settings.looping));
                let base = (&mut animator.base, animator.settings.looping);
                for (track, looping) in layers.chain([base]) {
                    if track.current == Some(place) {
                        track.clock.looping = clip.looping.unwrap_or(looping);
                    }
                }
            }
            let clips = animator.clips.iter();
            animator.values = clips
                .map(|clip| Animator::bind_values(&animator.rig, clip))
                .collect();
            animator.bind_loose();
            if let Some(ways) = &mut animator.ways {
                *ways = Ways::new(
                    &animator.rig,
                    &animator.clips,
                    std::mem::take(&mut ways.carriers),
                );
            }
            animator.evaluate();
        }
    }

    /// Take another state of a controller for the one of the file `path`.
    pub fn replace_controller(&mut self, path: &str, graph: &Arc<Controller>) {
        for animator in &mut self.animators {
            if animator.settings.controller.as_deref() != Some(path) {
                continue;
            }
            let find = |name: &str| animator.find(name);
            let looping = animator.settings.looping;
            let mut machine = Machine::new(graph, &animator.rig, looping, find);
            machine.restart(&animator.clips);
            if let Some(before) = &animator.machine {
                machine.go_on(before, &animator.clips);
            }
            animator.machine = Some(machine);
            animator.settings.graph = Some(graph.clone());
            animator.evaluate();
        }
    }

    /// Give the Animator of `node` one more clip.
    pub fn add_clip(&mut self, node: u32, path: &str, clip: Arc<ModelClip>) -> Result<()> {
        if self.has_clip(node, path) {
            return Ok(());
        }
        let animator = self.of(node)?;
        let avatar = animator.avatar.as_deref();
        let clip = Arc::new(BoundClip::bind_avatar(clip, &animator.rig, avatar));
        if let Some(ways) = &mut animator.ways {
            let motion = RootMotion::of(&animator.rig, &clip, &ways.carriers);
            ways.motions.push(motion);
        }
        let values = Animator::bind_values(&animator.rig, &clip);
        animator.values.push(values);
        animator.clips.push(clip.clone());
        animator.bind_loose();
        animator.settings.clips.push(path.to_owned());
        if let Some(mut machine) = animator.machine.take() {
            machine.bind(|name| animator.find(name));
            animator.machine = Some(machine);
        }
        self.note(&clip);
        Ok(())
    }

    pub fn status(&self, root: u32) -> Option<AnimatorStatus> {
        self.animators
            .iter()
            .find(|animator| animator.root == root)
            .map(Animator::status)
    }

    /// The animated local matrix of a node (relative to its parent), when
    /// an Animator with a clip drives it.
    pub fn local(&self, node: u32) -> Option<Mat4> {
        let of = |lookup: &BTreeMap<u32, (usize, usize)>| {
            let &(animator, rig) = lookup.get(&node)?;
            let animator = &self.animators[animator];
            Some((animator.local(rig)?, animator.drives(rig)))
        };
        let main = of(&self.lookup);
        if self.under.is_empty() || main.is_some_and(|(_, drives)| drives) {
            return main.map(|(local, _)| local);
        }
        // What the clip of the Animator leaves at rest an Animation has.
        let under = of(&self.under).filter(|(_, drives)| *drives || main.is_none());
        under.or(main).map(|(local, _)| local)
    }

    /// Whether objects of the scene lost their Animator since the last time.
    pub(crate) fn take_lost(&mut self) -> bool {
        std::mem::take(&mut self.lost)
    }

    /// Where the objects of each Animator are among those of the scene, its
    /// own first; `find` is asked with where one was the last time.
    pub(crate) fn places(
        &mut self,
        find: impl Fn(u32, usize) -> Option<usize>,
        mut give: impl FnMut(&[u32]),
    ) {
        for animator in &mut self.animators {
            animator.find_places(&find);
            give(&animator.places);
        }
    }

    /// Give the places of the objects whose poses changed since the last time
    /// their matrices, None where no clip drives them.
    pub(crate) fn take_changed(
        &mut self,
        find: impl Fn(u32, usize) -> Option<usize>,
        mut give: impl FnMut(usize, Option<Mat4>),
    ) {
        let ready = |animator: &mut &mut Animator| {
            let mut locals = std::mem::take(&mut animator.locals);
            locals.clear();
            locals.extend((0..animator.nodes.len()).map(|rig| animator.local(rig)));
            animator.locals = locals;
        };
        let changed = self.animators.iter_mut();
        let mut changed: Vec<_> = changed.filter(|animator| animator.changed).collect();
        match changed.len() < 16 {
            true => changed.iter_mut().for_each(ready),
            false => changed.par_iter_mut().with_min_len(8).for_each(ready),
        }
        for at in 0..self.animators.len() {
            if !std::mem::take(&mut self.animators[at].changed) {
                continue;
            }
            let shared = self.animators[at].under || self.beside(at).is_some();
            self.animators[at].find_places(&find);
            let animator = &self.animators[at];
            for (rig, &node) in animator.nodes.iter().enumerate().skip(1) {
                let local = match shared {
                    true => self.local(node),
                    false => animator.locals[rig],
                };
                give(animator.places[rig] as usize, local);
            }
        }
    }

    pub(crate) fn is_changed(&self) -> bool {
        self.lost || self.animators.iter().any(|animator| animator.changed)
    }

    /// Every animated node with its local matrix.
    pub fn locals(&self) -> impl Iterator<Item = (u32, Mat4)> + '_ {
        self.animators
            .iter()
            .filter(|animator| animator.plays())
            .flat_map(|animator| {
                animator
                    .nodes
                    .iter()
                    .enumerate()
                    .skip(1)
                    .filter_map(|(rig, &node)| {
                        let local = animator.local(rig)?;
                        // Each object is given once.
                        let (main, under) = (self.lookup.get(&node), self.under.get(&node));
                        match (animator.under, main, under) {
                            (true, Some(&(main, _)), _) if self.animators[main].plays() => None,
                            (false, _, Some(_)) => Some((node, self.local(node)?)),
                            _ => Some((node, local)),
                        }
                    })
            })
    }
}

/// How one clip of an Animator binds to its object's hierarchy.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ClipReport {
    pub path: String,
    /// Made for another humanoid and retargeted (Unity's Humanoid).
    pub retargeted: bool,
    /// Bones a retargeted clip drives.
    pub mapped: usize,
    /// Channels whose bone is not found (played as is).
    pub missing: usize,
    /// What a retargeted clip moves that is not carried over, with the
    /// reason; None: nothing.
    pub dropped: Option<String>,
}

/// Bind each loaded clip of `settings` to the hierarchy under `root`.
/// Clips that are not loaded are left out.
pub fn clip_reports(
    document: &Document,
    root: u32,
    settings: &AnimatorSettings,
    clips: &BTreeMap<String, Arc<ModelClip>>,
    avatars: &BTreeMap<String, Arc<Avatar>>,
) -> Vec<ClipReport> {
    let loaded = AnimatorSettings {
        clips: settings
            .clips
            .iter()
            .filter(|path| clips.contains_key(*path))
            .cloned()
            .collect(),
        clip: 0,
        ..settings.clone()
    };
    let components = BTreeMap::from([(root, loaded)]);
    let Ok(animators) = SceneAnimators::with_avatars(document, &components, clips, avatars) else {
        return Vec::new();
    };
    animators
        .animators
        .first()
        .map(|animator| {
            animator
                .settings
                .clips
                .iter()
                .zip(&animator.clips)
                .map(|(path, clip)| ClipReport {
                    path: path.clone(),
                    retargeted: clip.retargeted(),
                    mapped: clip.mapped(),
                    missing: clip.missing(),
                    dropped: dropped(clip),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Clip names of loaded clips, by file (for inspectors).
pub fn clip_name(clips: &BTreeMap<String, Arc<ModelClip>>, path: &str) -> Option<String> {
    clips.get(path).map(|clip| clip.name.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_animation::model::Channel;
    use axiom_animation::Interpolation;
    use axiom_scene::{Node, Transform};

    fn document() -> Document {
        let node = |id: u32, name: &str, parent: Option<u32>, x: f32| Node {
            id,
            name: name.into(),
            parent,
            transform: Transform {
                translation: [x, 0.0, 0.0],
                ..Transform::default()
            },
            asset: None,
        };
        Document {
            version: 1,
            nodes: vec![
                node(1, "Hero", None, 5.0),
                node(2, "Armature", Some(1), 0.0),
                node(3, "Hips", Some(2), 0.0),
                node(4, "Arm", Some(3), 1.0),
            ],
        }
    }

    fn clips() -> BTreeMap<String, Arc<ModelClip>> {
        let clip = |name: &str, angle: f32| {
            Arc::new(ModelClip {
                version: 1,
                name: name.into(),
                duration: 1.0,
                channels: vec![Channel {
                    path: "Armature/Hips".into(),
                    property: Property::Rotation,
                    interpolation: Interpolation::Linear,
                    times: vec![0.0, 1.0],
                    values: vec![
                        [0.0, 0.0, 0.0, 1.0],
                        glam::Quat::from_rotation_z(angle).to_array(),
                    ],
                }],
                skeleton: Vec::new(),
                avatar: None,
                ..Default::default()
            })
        };
        BTreeMap::from([
            ("Hero/anim-0.aanim".to_owned(), clip("Wave", 1.0)),
            ("Hero/anim-1.aanim".to_owned(), clip("Run", -1.0)),
        ])
    }

    #[test]
    fn clips_change_smoothly_when_asked_to() {
        let settings = AnimatorSettings {
            clips: vec!["Hero/anim-0.aanim".into(), "Hero/anim-1.aanim".into()],
            looping: false,
            ..AnimatorSettings::default()
        };
        let components = BTreeMap::from([(1, settings)]);
        let mut animators = SceneAnimators::new(&document(), &components, &clips()).unwrap();
        // The turn of the hips: Wave goes to 1 radian in a second, Run to -1.
        let turn = |animators: &SceneAnimators| {
            let (_, rotation, _) = animators.local(3).unwrap().to_scale_rotation_translation();
            rotation.to_scaled_axis().z
        };
        let near = |value: f32, wanted: f32| {
            assert!((value - wanted).abs() < 0.01, "{value} instead of {wanted}");
        };
        let ask = |animators: &mut SceneAnimators, action| {
            assert!(animators.apply(&AnimationRequest { node: 1, action }));
        };
        let fade = |name: &str, seconds| AnimationAction::CrossFade(name.into(), seconds);
        animators.advance(0.5);
        ask(&mut animators, fade("Run", 0.2));
        near(turn(&animators), 0.5);
        animators.advance(0.1);
        // Half of Wave, which went on to 0.6, and half of Run at -0.1.
        near(turn(&animators), 0.25);
        // Asked every frame, as scripts do, it does not start over.
        ask(&mut animators, fade("Run", 0.2));
        near(turn(&animators), 0.25);
        // Turned back half way: from the pose of that moment.
        ask(&mut animators, fade("Wave", 0.2));
        near(turn(&animators), 0.25);
        animators.advance(0.1);
        near(turn(&animators), 0.175);
        animators.advance(0.1);
        near(turn(&animators), 0.2);
        // Stopping keeps the pose, and a change may start from it.
        ask(&mut animators, fade("Run", 0.4));
        animators.advance(0.2);
        let stopped = turn(&animators);
        ask(&mut animators, AnimationAction::Stop);
        animators.advance(0.2);
        near(turn(&animators), stopped);
        ask(&mut animators, fade("Run", 0.2));
        near(turn(&animators), stopped);
        // A clip that ends before the change does not hold it up.
        ask(&mut animators, AnimationAction::Play("Wave".into()));
        near(turn(&animators), 0.0);
        ask(&mut animators, fade("Run", 2.0));
        for _ in 0..25 {
            animators.advance(0.1);
        }
        near(turn(&animators), -1.0);
        assert!(!animators.apply(&AnimationRequest {
            node: 1,
            action: fade("Fly", 0.2),
        }));
    }

    /// Scripts ask for the same clip every tick: that is no other pose.
    #[test]
    fn only_poses_that_changed_are_given() {
        let settings = AnimatorSettings {
            clips: vec!["Hero/anim-0.aanim".into(), "Hero/anim-1.aanim".into()],
            ..AnimatorSettings::default()
        };
        let components = BTreeMap::from([(1, settings)]);
        let mut animators = SceneAnimators::new(&document(), &components, &clips()).unwrap();
        let given = |animators: &mut SceneAnimators| {
            let mut given = Vec::new();
            let find = |node: u32, _: usize| Some(node as usize);
            animators.take_changed(find, |node, local| given.push((node, local.is_some())));
            given
        };
        assert_eq!(given(&mut animators), [(2, true), (3, true), (4, true)]);
        assert!(!animators.is_changed());
        let ask = |animators: &mut SceneAnimators, clip: &str| {
            let action = AnimationAction::CrossFade(clip.into(), 0.2);
            animators.apply(&AnimationRequest { node: 1, action });
            animators.is_changed()
        };
        assert!(!ask(&mut animators, "Wave"));
        assert!(ask(&mut animators, "Run"));
        assert_eq!(given(&mut animators).len(), 3);
        animators.advance_where(0.1, |_| false);
        assert!(!animators.is_changed());
        animators.advance(0.1);
        assert!(animators.is_changed());
        // Its objects are told to go back when it goes.
        let taken = animators.split(|node| node == 1);
        assert!(animators.take_lost() && !animators.take_lost());
        assert_eq!(taken.roots().collect::<Vec<_>>(), [1]);
    }

    /// Beside an Animator an Animation has the bones that one's clip has no
    /// keys for, and all of them while it plays nothing.
    #[test]
    fn an_animation_plays_beside_an_animator() {
        let mut clips = clips();
        let mut arm = ModelClip::clone(&clips["Hero/anim-1.aanim"]);
        arm.name = "Arm".into();
        let mut channel = arm.channels[0].clone();
        channel.path = "Armature/Hips/Arm".into();
        arm.channels.push(channel);
        clips.insert("Hero/arm.aanim".into(), Arc::new(arm));
        let of = |clip: &str| AnimatorSettings {
            clips: vec![clip.into()],
            ..Default::default()
        };
        let animator = BTreeMap::from([(1, of("Hero/anim-0.aanim"))]);
        let animation = BTreeMap::from([(1, of("Hero/arm.aanim"))]);
        let none = BTreeMap::new();
        let mut both =
            SceneAnimators::with_animations(&document(), &animator, &animation, &clips, &none)
                .unwrap();
        both.advance(0.5);
        let turn = |all: &SceneAnimators, node: u32| {
            let local = all.local(node).unwrap();
            local.to_scale_rotation_translation().1.to_scaled_axis().z
        };
        assert!(turn(&both, 3) > 0.1, "the hips are the Animator's");
        assert!(turn(&both, 4) < -0.1, "the arm is the Animation's");
        assert_eq!(both.locals().count(), 3);
        let mut given = BTreeMap::new();
        let find = |node: u32, _: usize| Some(node as usize);
        both.take_changed(find, |node, local| {
            given.insert(node as u32, local);
        });
        assert_eq!(given[&4], both.local(4));
        // Scripts reach the clips of both.
        let play = |name: &str| AnimationRequest {
            node: 1,
            action: AnimationAction::Play(name.into()),
        };
        assert!(both.apply(&play("Arm")) && !both.apply(&play("Fly")));
        let part = both.split(|root| root == 1);
        assert!(turn(&part, 4) < -0.1 && both.is_empty());
        // Without an Animator that plays, the Animation has it all.
        let idle = AnimatorSettings {
            play_on_start: false,
            ..of("Hero/anim-0.aanim")
        };
        let idle = BTreeMap::from([(1, idle)]);
        let mut both =
            SceneAnimators::with_animations(&document(), &idle, &animation, &clips, &none).unwrap();
        both.advance(0.5);
        assert!(turn(&both, 3) < -0.1 && both.locals().count() == 3);
    }

    #[test]
    fn animators_play_switch_stop_and_restart() {
        let settings = AnimatorSettings {
            clips: vec!["Hero/anim-0.aanim".into(), "Hero/anim-1.aanim".into()],
            ..AnimatorSettings::default()
        };
        let components = BTreeMap::from([(1, settings.clone())]);
        let mut animators = SceneAnimators::new(&document(), &components, &clips()).unwrap();
        assert_eq!(animators.status(1).unwrap().clip.as_deref(), Some("Wave"));
        assert!(animators.local(1).is_none(), "the root keeps its transform");
        let rest = animators.local(4).unwrap();
        assert!((rest.w_axis.x - 1.0).abs() < 1e-5);
        animators.advance(0.5);
        let hips = animators.local(3).unwrap();
        assert!(hips.x_axis.y > 0.1, "Wave turns the hips: {hips:?}");
        // Scripts switch clips by name; repeating Play does not restart.
        let run = AnimationRequest {
            node: 4,
            action: AnimationAction::Play("Run".into()),
        };
        assert!(animators.apply(&run));
        animators.advance(0.25);
        assert!(animators.apply(&run));
        let status = animators.status(1).unwrap();
        assert_eq!(status.clip.as_deref(), Some("Run"));
        assert!((status.time - 0.25).abs() < 1e-5);
        assert!(animators.local(3).unwrap().x_axis.y < -0.05);
        assert!(!animators.apply(&AnimationRequest {
            node: 1,
            action: AnimationAction::Play("Fly".into()),
        }));
        assert!(animators.apply(&AnimationRequest {
            node: 1,
            action: AnimationAction::Stop,
        }));
        animators.advance(0.25);
        assert!((animators.status(1).unwrap().time - 0.25).abs() < 1e-5);
        animators.restart();
        assert_eq!(animators.status(1).unwrap().clip.as_deref(), Some("Wave"));
        assert_eq!(animators.locals().count(), 3);
        // Validation and missing data.
        let mut bad = settings.clone();
        bad.clips.push("../x.aanim".into());
        assert!(bad.validate().is_err());
        bad = settings.clone();
        bad.clip = 5;
        assert!(bad.validate().is_err());
        bad = settings.clone();
        bad.speed = 50.0;
        assert!(bad.validate().is_err());
        assert!(SceneAnimators::new(&document(), &components, &BTreeMap::new()).is_err());
        let idle = AnimatorSettings {
            play_on_start: false,
            ..settings
        };
        let animators =
            SceneAnimators::new(&document(), &BTreeMap::from([(1, idle)]), &clips()).unwrap();
        assert!(animators.local(3).is_none() && !animators.status(1).unwrap().playing);
    }

    /// A walk of hips and arm, a wave of the arm, a nod added to both.
    fn layered(layers: Vec<AnimatorLayer>) -> SceneAnimators {
        let clip = |name: &str, bones: &[(&str, f32, f32)], seconds: f32| {
            let channels = bones.iter().map(|(path, from, to)| Channel {
                path: (*path).into(),
                property: Property::Rotation,
                interpolation: Interpolation::Linear,
                times: vec![0.0, seconds],
                values: [*from, *to]
                    .map(|angle| glam::Quat::from_rotation_z(angle).to_array())
                    .to_vec(),
            });
            Arc::new(ModelClip {
                version: 1,
                name: name.into(),
                duration: seconds,
                channels: channels.collect(),
                skeleton: Vec::new(),
                avatar: None,
                ..Default::default()
            })
        };
        let (hips, arm) = ("Armature/Hips", "Armature/Hips/Arm");
        let clips = BTreeMap::from([
            (
                "Walk.aanim".to_owned(),
                clip("Walk", &[(hips, 0.5, 0.5), (arm, 0.2, 0.2)], 1.0),
            ),
            (
                "Wave.aanim".to_owned(),
                clip("Wave", &[(hips, -1.0, -1.0), (arm, 1.0, 1.0)], 1.0),
            ),
            (
                "Kick.aanim".to_owned(),
                clip("Kick", &[(arm, 0.7, 1.0)], 1.0),
            ),
        ]);
        let settings = AnimatorSettings {
            clips: clips.keys().cloned().collect(),
            clip: 1,
            layers,
            ..Default::default()
        };
        settings.validate().unwrap();
        SceneAnimators::new(&document(), &BTreeMap::from([(1, settings)]), &clips).unwrap()
    }

    fn angle(animators: &SceneAnimators, node: u32) -> f32 {
        let (_, turn, _) = animators
            .local(node)
            .unwrap()
            .to_scale_rotation_translation();
        2.0 * turn.z.atan2(turn.w)
    }

    #[track_caller]
    fn stands(animators: &SceneAnimators, hips: f32, arm: f32) {
        let found = (angle(animators, 3), angle(animators, 4));
        assert!(
            (found.0 - hips).abs() < 1e-3 && (found.1 - arm).abs() < 1e-3,
            "{found:?} for {hips} {arm}"
        );
    }

    fn upper(additive: bool) -> AnimatorLayer {
        AnimatorLayer {
            name: "Upper".into(),
            bones: vec!["arm".into()],
            additive,
            ..Default::default()
        }
    }

    fn on(layer: &str, clip: &str, fade: f32) -> AnimationRequest {
        let play = Play {
            layer: Some(layer.into()),
            ..Play::new(clip.into(), fade)
        };
        AnimationRequest {
            node: 1,
            action: AnimationAction::With(play),
        }
    }

    #[test]
    fn a_layer_moves_its_bones_over_the_main_clip() {
        let mut animators = layered(vec![upper(false)]);
        stands(&animators, 0.5, 0.2);
        // Hips are not of the layer, though its clip moves them.
        assert!(animators.apply(&on("Upper", "Wave", 0.2)));
        stands(&animators, 0.5, 0.2);
        animators.advance(0.1);
        stands(&animators, 0.5, 0.6);
        animators.advance(0.1);
        stands(&animators, 0.5, 1.0);
        let status = animators.layer_status(1, "Upper").unwrap();
        assert_eq!(
            (status.clip.as_deref(), status.playing),
            (Some("Wave"), true)
        );
        // The clip is played once; the main one takes the arm back.
        (0..90).for_each(|_| animators.advance(0.01));
        assert!(!animators.layer_status(1, "Upper").unwrap().playing);
        let arm = angle(&animators, 4);
        assert!((0.5..0.75).contains(&arm), "{arm}");
        (0..15).for_each(|_| animators.advance(0.01));
        stands(&animators, 0.5, 0.2);
        assert_eq!(animators.layer_status(1, "Upper").unwrap().clip, None);
        // Half the weight, and stopped at once.
        animators
            .set_layer(1, "Upper", |layer| {
                layer.weight = 0.5;
                Ok(())
            })
            .unwrap();
        animators.apply(&on("Upper", "Wave", 0.0));
        stands(&animators, 0.5, 0.6);
        let stop = AnimationAction::StopLayer("Upper".into(), 0.0);
        animators.apply(&AnimationRequest {
            node: 1,
            action: stop,
        });
        stands(&animators, 0.5, 0.2);
        for (layer, clip) in [("Lower", "Wave"), ("Upper", "Swim")] {
            assert!(!animators.apply(&on(layer, clip, 0.0)));
        }
    }

    #[test]
    fn a_layer_adds_what_its_clip_does_since_its_start() {
        let mut animators = layered(vec![upper(true)]);
        animators.apply(&on("Upper", "Kick.aanim", 0.0));
        stands(&animators, 0.5, 0.2);
        animators.advance(0.5);
        stands(&animators, 0.5, 0.35);
        // Held at its end, and twice as fast back.
        let play = Play {
            layer: Some("Upper".into()),
            hold: true,
            speed: 2.0,
            time: Some(0.5),
            restart: true,
            ..Play::new("Kick".into(), 0.0)
        };
        let action = AnimationAction::With(play);
        animators.apply(&AnimationRequest { node: 1, action });
        stands(&animators, 0.5, 0.35);
        animators.advance(0.125);
        stands(&animators, 0.5, 0.425);
        animators.advance(5.0);
        stands(&animators, 0.5, 0.5);
        // The Animator may be slower; a restart forgets it all.
        animators.set_speed(1, 0.5).unwrap();
        assert_eq!(animators.speed(1), Some(0.5));
        animators.advance(0.5);
        assert!((animators.status(1).unwrap().time - 0.875).abs() < 1e-3);
        animators.restart();
        assert_eq!(animators.speed(1), Some(1.0));
        stands(&animators, 0.5, 0.2);
    }

    #[test]
    fn layers_are_checked_and_may_play_alone() {
        let mut animators = layered(Vec::new());
        let unknown = animators.set_layer(1, "Legs", |layer| {
            layer.bones = vec!["Tail".into()];
            Ok(())
        });
        assert!(unknown.unwrap_err().0.contains("Tail"));
        assert!(animators.set_layer(9, "Legs", |_| Ok(())).is_err());
        for at in 0..MAX_ANIMATOR_LAYERS {
            animators
                .set_layer(1, &format!("L{at}"), |_| Ok(()))
                .unwrap();
        }
        let error = animators.set_layer(1, "More", |_| Ok(())).unwrap_err().0;
        assert!(error.contains("32") && error.contains("33"), "{error}");
        // Switched off and on again the layers made by scripts are there,
        // silent; a restart takes them away.
        animators.set_speed(1, 2.0).unwrap();
        animators.apply(&on("L0", "Wave", 0.0));
        animators.resume_where(|_| true);
        assert_eq!(animators.layer_status(1, "L0").unwrap().clip, None);
        stands(&animators, 0.5, 0.2);
        assert!(animators.apply(&on("L0", "Wave", 0.0)));
        stands(&animators, -1.0, 1.0);
        assert_eq!(animators.speed(1), Some(2.0));
        animators.restart();
        assert_eq!(animators.layer_status(1, "L0"), None);
        let twice = AnimatorSettings {
            layers: vec![upper(false), upper(true)],
            ..Default::default()
        };
        assert!(twice.validate().is_err());
        // Without a main clip only what the layer moves is moved.
        let mut settings = animators.animators.remove(0).settings;
        settings.play_on_start = false;
        settings.layers = vec![AnimatorLayer {
            clip: Some(0),
            ..upper(false)
        }];
        let clip = |path: &String| {
            (
                path.clone(),
                layered(Vec::new()).animators[0].clips
                    [settings.clips.iter().position(|own| own == path).unwrap()]
                .clip()
                .clone(),
            )
        };
        let clips = settings.clips.iter().map(clip).collect();
        let alone =
            SceneAnimators::new(&document(), &BTreeMap::from([(1, settings)]), &clips).unwrap();
        assert!(alone.local(3).is_none() && alone.local(4).is_some());
    }

    /// What a clip loses on the way to other bones is told once, whoever
    /// has it, and an avatar that is not there stops the game from starting.
    #[test]
    fn lost_movements_are_told_once() {
        let mut nodes = Vec::new();
        let bones = [
            ("Hips", None, [0.0, 1.0, 0.0]),
            ("Chest", Some(0), [0.0, 0.4, 0.0]),
            ("Arm.L", Some(1), [0.2, 0.0, 0.0]),
            ("ForeArm.L", Some(2), [0.3, 0.0, 0.0]),
            ("Arm.R", Some(1), [-0.2, 0.0, 0.0]),
            ("ForeArm.R", Some(4), [-0.3, 0.0, 0.0]),
            ("UpLeg.L", Some(0), [0.1, 0.0, 0.0]),
            ("Leg.L", Some(6), [0.0, -0.5, 0.0]),
            ("UpLeg.R", Some(0), [-0.1, 0.0, 0.0]),
            ("Leg.R", Some(8), [0.0, -0.5, 0.0]),
        ];
        let mut skeleton: Vec<axiom_animation::model::RestBone> = Vec::new();
        for (name, parent, translation) in bones {
            let above = parent.map_or(String::new(), |parent: usize| {
                format!("{}/", skeleton[parent].path)
            });
            skeleton.push(axiom_animation::model::RestBone {
                path: format!("{above}{name}"),
                parent,
                translation,
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0; 3],
            });
        }
        for figure in 0..2 {
            let first = figure * 100 + 1;
            let node = |id, name: &str, parent, translation| Node {
                id,
                name: name.into(),
                parent,
                transform: Transform {
                    translation,
                    ..Default::default()
                },
                asset: None,
            };
            nodes.push(node(first, "Figure", None, [0.0; 3]));
            for (at, (name, parent, place)) in bones.iter().enumerate() {
                let parent = parent.map_or(first, |parent| first + 1 + parent as u32);
                let place = if at == 0 { [0.0, 0.9, 0.0] } else { *place };
                nodes.push(node(first + 1 + at as u32, name, Some(parent), place));
            }
        }
        let scene = axiom_scene::Scene::new(Document { version: 1, nodes }).unwrap();
        let clip = Arc::new(ModelClip {
            version: 1,
            name: "Walk".into(),
            duration: 1.0,
            channels: vec![Channel {
                path: skeleton[3].path.clone(),
                property: Property::Translation,
                interpolation: Default::default(),
                times: vec![0.0, 1.0],
                values: vec![[0.3, 0.0, 0.0, 0.0], [0.3, 0.2, 0.0, 0.0]],
            }],
            skeleton: skeleton.clone(),
            avatar: None,
            ..Default::default()
        });
        let start = |avatar: Option<&str>, known: bool| {
            let settings = AnimatorSettings {
                clips: vec!["Walk.aanim".into()],
                avatar: avatar.map(str::to_owned),
                ..Default::default()
            };
            let components = BTreeMap::from([(1, settings.clone()), (101, settings)]);
            let clips = BTreeMap::from([("Walk.aanim".to_owned(), clip.clone())]);
            let own = Arc::new(Avatar::of(skeleton.clone()));
            let avatars = known.then(|| ("Hero.aavatar".to_owned(), own));
            let rules = crate::Rules::physics_only(vec![]);
            crate::Game::with_setup(&scene, &rules, |setup| {
                setup.set_behaviors(&[])?;
                setup.set_avatar_animators(
                    &components,
                    &clips,
                    &avatars.clone().into_iter().collect(),
                )
            })
        };
        let mut game = start(None, false).unwrap();
        crate::script_tests::steps(&mut game, 5);
        let told = game.drain_script_logs();
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!(told[0].kind, crate::behaviors::LogKind::Warning);
        for part in ["Walk", "at 1.000, here at 0.900", "shifts of ForeArm.L;"] {
            assert!(told[0].text.contains(part), "{}", told[0].text);
        }
        // With the avatar the clip is played as it is.
        let mut game = start(Some("Hero.aavatar"), true).unwrap();
        crate::script_tests::steps(&mut game, 5);
        assert!(game.drain_script_logs().is_empty());
        let error = start(Some("Hero.aavatar"), false).err().unwrap();
        assert!(error.0.contains("Hero.aavatar"), "{error}");
        assert!(start(Some("../Hero.aavatar"), true).is_err());
    }
}
