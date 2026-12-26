//! Animator components (Unity's Animator, simplified): an object plays
//! imported clips (`.aanim`) on its child hierarchy. Clips address nodes by
//! path from the Animator's object, so every placed copy of a model
//! animates its own bones. Settings are authored data; playback runs at the
//! fixed step without JSON or allocation per frame.
use axiom_animation::model::{BoundClip, Clock, ModelClip, Pose, Rig, RigNode};
use axiom_core::{Error, Result};
use axiom_scene::Document;
use glam::Mat4;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

pub const MAX_ANIMATORS: usize = 512;
pub const MAX_ANIMATOR_CLIPS: usize = 64;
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
        }
    }
}

/// A relative clip path inside the asset root.
pub fn valid_clip_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 512
        && path.to_ascii_lowercase().ends_with(".aanim")
        && !path.starts_with(['/', '\\'])
        && !path.contains(':')
        && !path.split(['/', '\\']).any(|part| part == "..")
}

impl AnimatorSettings {
    pub fn validate(&self) -> Result<()> {
        if self.clips.len() > MAX_ANIMATOR_CLIPS {
            return Err(Error(format!(
                "an Animator can hold at most {MAX_ANIMATOR_CLIPS} clips"
            )));
        }
        if let Some(path) = self.clips.iter().find(|path| !valid_clip_path(path)) {
            return Err(Error(format!(
                "animation clip {path} must be an .aanim file under the project"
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
        Ok(())
    }
}

/// What a script asked its Animator to do: `ctx.play_animation = "Walk"`,
/// `ctx.play_animation("Walk", 0.2)` or `ctx.stop_animation = true`.
#[derive(Debug, Clone, PartialEq)]
pub enum AnimationAction {
    Play(String),
    /// Go over to a clip within some seconds (Unity's
    /// `CrossFadeInFixedTime`).
    CrossFade(String, f32),
    Stop,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AnimationRequest {
    pub node: u32,
    pub action: AnimationAction,
}

/// Playback state of one Animator, for inspectors and agents.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AnimatorStatus {
    pub clip: Option<String>,
    pub time: f32,
    pub duration: f32,
    pub playing: bool,
    /// Bone channels whose node is missing (renamed or deleted).
    pub missing: usize,
    /// The clip was made for another humanoid and is retargeted.
    pub retargeted: bool,
}

/// A change from one clip to another under way.
struct Fade {
    /// The clip being left, which goes on meanwhile. None: from the pose
    /// the Animator had.
    from: Option<(usize, Clock)>,
    elapsed: f32,
    seconds: f32,
}

struct Animator {
    root: u32,
    rig: Rig,
    /// Node id of each rig node.
    nodes: Vec<u32>,
    clips: Vec<Arc<BoundClip>>,
    settings: AnimatorSettings,
    current: Option<usize>,
    clock: Clock,
    pose: Pose,
    fade: Option<Fade>,
    /// The pose being left while `fade` is set.
    left: Pose,
    /// The pose is another one than its objects were last given.
    changed: bool,
}

impl Animator {
    fn restart(&mut self) {
        self.fade = None;
        self.current = (self.settings.play_on_start && !self.clips.is_empty())
            .then_some(self.settings.clip.min(self.clips.len().saturating_sub(1)));
        self.clock = Clock {
            time: 0.0,
            speed: self.settings.speed,
            looping: self.settings.looping,
            playing: self.current.is_some(),
            wrap: self.settings.wrap,
        };
        self.evaluate();
    }

    fn evaluate(&mut self) {
        self.changed = true;
        let clip = self.current.and_then(|index| self.clips.get(index));
        self.pose
            .evaluate(&self.rig, clip.map(|clip| &**clip), self.clock.time);
        if let Some(fade) = &self.fade {
            if let Some((clip, clock)) = &fade.from {
                let clip = self.clips.get(*clip).map(|clip| &**clip);
                self.left.evaluate(&self.rig, clip, clock.time);
            }
            let left = 1.0 - fade.elapsed / fade.seconds;
            self.pose.blend(&self.rig, &self.left, left);
        }
    }

    fn advance(&mut self, seconds: f32) {
        let Some(clip) = self.current else {
            return;
        };
        if !self.clock.playing && self.fade.is_none() {
            return;
        }
        self.clock.advance(seconds, self.clips[clip].duration());
        if let Some(fade) = &mut self.fade {
            fade.elapsed += seconds;
            if let Some((clip, clock)) = &mut fade.from {
                clock.advance(seconds, self.clips[*clip].duration());
            }
            if fade.elapsed >= fade.seconds {
                self.fade = None;
            }
        }
        self.evaluate();
    }

    /// Play a clip from its start, going over to it within `fade` seconds.
    fn play(&mut self, index: usize, restart: bool, fade: f32) {
        if !restart && self.current == Some(index) && self.clock.playing {
            return;
        }
        let was = self.fade.take();
        if fade > 0.0 {
            // A change interrupted by another goes on from where it was.
            let from = (was.is_none() && self.clock.playing)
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
            self.clips[index].duration()
        } else {
            0.0
        };
        self.clock.playing = true;
        self.evaluate();
    }

    fn play_named(&mut self, name: &str, fade: f32) -> bool {
        let index = self.clips.iter().position(|clip| clip.name() == name);
        if let Some(index) = index {
            self.play(index, false, fade.clamp(0.0, MAX_ANIMATION_FADE));
        }
        index.is_some()
    }

    fn status(&self) -> AnimatorStatus {
        let clip = self.current.and_then(|index| self.clips.get(index));
        AnimatorStatus {
            clip: clip.map(|clip| clip.name().to_owned()),
            time: self.clock.time,
            duration: clip.map_or(0.0, |clip| clip.duration()),
            playing: self.clock.playing && clip.is_some(),
            missing: clip.map_or(0, |clip| clip.missing()),
            retargeted: clip.is_some_and(|clip| clip.retargeted()),
        }
    }
}

/// The Animators of a scene, built once for a fixed hierarchy.
#[derive(Default)]
pub struct SceneAnimators {
    animators: Vec<Animator>,
    /// Animated (non-root) node → (animator, rig node).
    lookup: BTreeMap<u32, (usize, usize)>,
    /// Some objects have no Animator any more.
    lost: bool,
}

impl SceneAnimators {
    /// `clips` holds the loaded clip of every path the components name.
    /// An Animator's hierarchy stops at objects with their own Animator.
    pub fn new(
        document: &Document,
        components: &BTreeMap<u32, AnimatorSettings>,
        clips: &BTreeMap<String, Arc<ModelClip>>,
    ) -> Result<Self> {
        if components.len() > MAX_ANIMATORS {
            return Err(Error(format!(
                "a scene can have at most {MAX_ANIMATORS} Animators"
            )));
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
        for (&root, settings) in components {
            settings.validate()?;
            let &start = index
                .get(&root)
                .ok_or_else(|| Error("Animator on an unknown object".into()))?;
            let mut nodes = vec![root];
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
                let nested = cursor > 0 && components.contains_key(&parent);
                if !nested {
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
            let rig = Rig::new(rig)?;
            // Copies of one object, like the instances of a prefab, have the
            // same bones under the same names.
            let same = result
                .animators
                .last()
                .filter(|last| last.settings.clips == settings.clips && last.rig == rig);
            let bound = match same {
                Some(last) => last.clips.clone(),
                None => settings
                    .clips
                    .iter()
                    .map(|path| {
                        let clip = clips
                            .get(path)
                            .ok_or_else(|| Error(format!("animation clip {path} is not loaded")))?;
                        BoundClip::bind(clip.clone(), &rig).map(Arc::new)
                    })
                    .collect::<Result<Vec<_>>>()?,
            };
            let pose = Pose::new(&rig);
            let left = pose.clone();
            let number = result.animators.len();
            for (rig_index, &node) in nodes.iter().enumerate().skip(1) {
                result.lookup.insert(node, (number, rig_index));
            }
            let mut animator = Animator {
                root,
                rig,
                nodes,
                clips: bound,
                settings: settings.clone(),
                current: None,
                clock: Clock {
                    time: 0.0,
                    speed: 1.0,
                    looping: true,
                    playing: false,
                    wrap: Default::default(),
                },
                pose,
                fade: None,
                left,
                changed: true,
            };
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
        let mut others = other.animators;
        others
            .iter_mut()
            .for_each(|animator| animator.changed = true);
        self.animators.append(&mut others);
    }

    /// Take out those of the objects `mine` accepts.
    pub fn split(&mut self, mine: impl Fn(u32) -> bool) -> Self {
        fn lookup(animators: &[Animator]) -> BTreeMap<u32, (usize, usize)> {
            let mut out = BTreeMap::new();
            for (number, animator) in animators.iter().enumerate() {
                for (rig, &node) in animator.nodes.iter().enumerate().skip(1) {
                    out.insert(node, (number, rig));
                }
            }
            out
        }
        let all = std::mem::take(&mut self.animators).into_iter();
        let (out, kept): (Vec<_>, Vec<_>) = all.partition(|animator| mine(animator.root));
        self.lookup = lookup(&kept);
        self.animators = kept;
        self.lost |= !out.is_empty();
        Self {
            lookup: lookup(&out),
            animators: out,
            lost: false,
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

    /// Advance the Animators `filter` accepts by `seconds`.
    pub fn advance_where(&mut self, seconds: f32, filter: impl Fn(u32) -> bool) {
        for animator in &mut self.animators {
            if filter(animator.root) {
                animator.advance(seconds);
            }
        }
    }

    pub fn advance(&mut self, seconds: f32) {
        self.advance_where(seconds, |_| true);
    }

    fn owner(&self, node: u32) -> Option<usize> {
        self.animators
            .iter()
            .position(|animator| animator.root == node)
            .or_else(|| self.lookup.get(&node).map(|&(animator, _)| animator))
    }

    /// Apply a script request to the Animator on `node` (or the one whose
    /// hierarchy holds it). Returns false for an unknown clip or object.
    pub fn apply(&mut self, request: &AnimationRequest) -> bool {
        let Some(owner) = self.owner(request.node) else {
            return false;
        };
        let animator = &mut self.animators[owner];
        match &request.action {
            AnimationAction::Play(name) => animator.play_named(name, 0.0),
            AnimationAction::CrossFade(name, seconds) => animator.play_named(name, *seconds),
            AnimationAction::Stop => {
                // It keeps the pose it has, between two clips too.
                animator.clock.playing = false;
                animator.fade = None;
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
            Some(index) if index < animator.clips.len() => animator.play(index, true, 0.0),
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
        let animator = &mut self.animators[owner];
        let Some(index) = animator.clips.iter().position(|clip| clip.name() == name) else {
            return false;
        };
        let duration = animator.clips[index].duration();
        animator.current = Some(index);
        animator.fade = None;
        animator.clock.playing = false;
        animator.clock.time = if time.is_finite() {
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
            animator.fade = None;
            let duration = animator
                .current
                .and_then(|index| animator.clips.get(index))
                .map_or(0.0, |clip| clip.duration());
            animator.clock.time = if time.is_finite() {
                time.clamp(0.0, duration)
            } else {
                0.0
            };
            animator.evaluate();
        }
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
        let &(animator, rig) = self.lookup.get(&node)?;
        let animator = &self.animators[animator];
        animator.current?;
        animator.pose.local(rig)
    }

    /// Whether objects of the scene lost their Animator since the last time.
    pub(crate) fn take_lost(&mut self) -> bool {
        std::mem::take(&mut self.lost)
    }

    /// Give the objects of the poses that changed since the last time their
    /// matrices, None where no clip drives them.
    pub(crate) fn take_changed(&mut self, mut give: impl FnMut(u32, Option<Mat4>)) {
        for animator in &mut self.animators {
            if !std::mem::take(&mut animator.changed) {
                continue;
            }
            let plays = animator.current.is_some();
            for (rig, &node) in animator.nodes.iter().enumerate().skip(1) {
                give(node, animator.pose.local(rig).filter(|_| plays));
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
            .filter(|animator| animator.current.is_some())
            .flat_map(|animator| {
                animator
                    .nodes
                    .iter()
                    .enumerate()
                    .skip(1)
                    .filter_map(|(rig, &node)| Some((node, animator.pose.local(rig)?)))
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
}

/// Bind each loaded clip of `settings` to the hierarchy under `root`.
/// Clips that are not loaded are left out.
pub fn clip_reports(
    document: &Document,
    root: u32,
    settings: &AnimatorSettings,
    clips: &BTreeMap<String, Arc<ModelClip>>,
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
    let Ok(animators) = SceneAnimators::new(document, &BTreeMap::from([(root, loaded)]), clips)
    else {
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
    use axiom_animation::model::{Channel, Property};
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
            animators.take_changed(|node, local| given.push((node, local.is_some())));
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
}
