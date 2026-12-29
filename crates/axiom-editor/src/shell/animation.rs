//! The clip open in the Animation window: the time shown, keys recorded by
//! moving bones and objects under an Animator, changes of a whole clip, hands
//! and feet that are pulled or held, and saving. Edited clips are kept in
//! memory until they are saved; previews and the running game use them.
use super::*;
use crate::project_commands::is_imported_clip;
use axiom_animation::avatar::Avatar;
use axiom_animation::edit::{self, Anchor, Change};
use axiom_animation::ik::Body;
use axiom_animation::model::{
    BoundClip, ClipEvent, ModelClip, Pose, Property, Rig, Value as ClipValue, ValueChannel,
};
use axiom_project::AnimatorSettings;
use glam::{Mat4, Quat, Vec3};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// Keys a clip of another skeleton gets a second, when it is copied for this
/// one.
const BAKE_RATE: f32 = 30.0;

pub(super) struct ClipEditor {
    root: u32,
    clip: String,
    time: f32,
    playing: bool,
    recording: bool,
    /// A change is made to all of the clip, not to a key at `time`.
    whole: bool,
    /// Moving a hand or a foot bends the arm or the leg.
    ik: bool,
    /// Frames a second of the time line.
    rate: f32,
    /// List all bones, not only the selected ones.
    all_bones: bool,
    /// Clips that get changes of a whole clip too.
    also: BTreeSet<String>,
    pins: Vec<Pin>,
    stage: Option<Stage>,
    clock: std::time::Instant,
}

/// A hand or a foot held at an object.
struct Pin {
    end: u32,
    target: u32,
    /// Where the end is, seen from the object.
    offset: Mat4,
}

/// The hierarchy under the Animator and the open clip on it.
struct Stage {
    revision: u64,
    rig: Rig,
    nodes: Vec<u32>,
    avatar: Option<Arc<Avatar>>,
    bound: BoundClip,
    pose: Pose,
    /// Upper bone, lower bone and end of the arms and legs.
    limbs: Vec<[usize; 3]>,
}

impl Stage {
    fn place(&self, id: u32) -> Option<usize> {
        self.nodes.iter().position(|node| *node == id)
    }

    fn bind(&self, clip: Arc<ModelClip>) -> BoundClip {
        BoundClip::bind_avatar(clip, &self.rig, self.avatar.as_deref())
    }

    fn under(&self, node: usize, of: usize) -> bool {
        let up = |node: &usize| self.rig.nodes()[*node].parent;
        std::iter::successors(Some(node), up).any(|node| node == of)
    }

    fn path(&self, clip: &BoundClip, node: usize) -> String {
        let known = clip.path_of(node).map(str::to_owned);
        known.unwrap_or_else(|| self.rig.path(node))
    }

    /// The object a value of a clip belongs to.
    fn holder(&self, own: &ValueChannel) -> Option<usize> {
        match own.path.as_str() {
            "" => Some(0),
            path => self.rig.find_loose(path),
        }
    }

    /// The path of the values of an object.
    fn value_path(&self, clip: &BoundClip, node: usize) -> String {
        let mut own = clip.clip().values.iter();
        let known = own.find(|own| self.holder(own) == Some(node));
        match (known, node) {
            (Some(own), _) => own.path.clone(),
            (None, 0) => String::new(),
            _ => self.path(clip, node),
        }
    }

    fn local(&self, node: usize) -> (Vec3, Quat, Vec3) {
        let local = self.pose.local(node).unwrap_or(Mat4::IDENTITY);
        let (scale, rotation, translation) = local.to_scale_rotation_translation();
        (translation, rotation, scale)
    }
}

/// A change of one node, from what it is now.
struct Edit {
    node: usize,
    from: Change,
    to: Change,
}

/// Where keys are, as the window lists them: an object and a time.
pub type KeyPlace = (u32, f32);

/// What is done with keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyAction {
    /// A key of the pose shown at the time shown.
    Add,
    Move,
    Copy,
    Delete,
}

/// Options of the window; what is None stays.
#[derive(Debug, Default, Clone, serde::Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AnimationView {
    pub time: Option<f32>,
    pub playing: Option<bool>,
    pub recording: Option<bool>,
    pub whole: Option<bool>,
    pub ik: Option<bool>,
    pub rate: Option<f32>,
    pub all_bones: Option<bool>,
    pub also: Option<BTreeSet<String>>,
}

/// A value of a clip in words.
fn value_name(value: &ClipValue) -> String {
    match value {
        ClipValue::Active => "active".into(),
        ClipValue::Color => "color".into(),
        ClipValue::Emission => "emission".into(),
        ClipValue::Light => "light".into(),
        ClipValue::Alpha => "alpha".into(),
        ClipValue::Shape(name) => format!("the shape {name}"),
    }
}

fn closed() -> Error {
    Error("no clip is open in the Animation window".into())
}

fn turned(a: Quat, b: Quat) -> bool {
    a.dot(b).abs() < 1.0 - 1e-7
}

impl ProjectSession {
    /// Open a clip of the Animator on `id` in the Animation window (none
    /// named: the one of the start), or close the window's clip.
    pub fn open_animation(&mut self, target: Option<(u32, Option<String>)>) -> Result<()> {
        let Some((id, clip)) = target else {
            self.animation = None;
            self.pose_version += 1;
            if self.play.is_none() {
                self.live_transforms.clear();
            }
            return Ok(());
        };
        let settings = self.animator_settings(id)?;
        let first = settings.clips.get(settings.clip).cloned();
        let clip = clip
            .or(first)
            .ok_or_else(|| Error("the Animator has no clips: make a new one".into()))?;
        if !settings.clips.contains(&clip) {
            return Err(Error(format!("the Animator has no clip {clip}")));
        }
        self.clip(&clip)
            .map_err(|error| Error(format!("{clip}: {error}")))?;
        let before = self.animation.take().filter(|editor| editor.root == id);
        let editor = match before {
            Some(before) => ClipEditor {
                clip,
                playing: false,
                stage: None,
                ..before
            },
            None => ClipEditor {
                root: id,
                clip,
                time: 0.0,
                playing: false,
                recording: false,
                whole: false,
                ik: true,
                rate: 30.0,
                all_bones: false,
                also: BTreeSet::new(),
                pins: Vec::new(),
                stage: None,
                clock: std::time::Instant::now(),
            },
        };
        self.animation = Some(editor);
        self.animator_preview = None;
        self.animation_asked = true;
        self.refresh_animation()
    }

    fn animator_settings(&self, id: u32) -> Result<AnimatorSettings> {
        let settings = self.project.animators.components.get(&id);
        settings
            .cloned()
            .ok_or_else(|| Error("the object has no Animator".into()))
    }

    pub fn set_animation_view(&mut self, view: AnimationView) -> Result<()> {
        let editor = self.animation.as_mut().ok_or_else(closed)?;
        let limits = |value: f32, most: f32| value.is_finite() && (0.0..=most).contains(&value);
        if view.time.is_some_and(|time| !limits(time, 3600.0)) {
            return Err(Error("the time must be 0 to 3600 seconds".into()));
        }
        if view
            .rate
            .is_some_and(|rate| !limits(rate, 240.0) || rate < 1.0)
        {
            return Err(Error("the frames of a second must be 1 to 240".into()));
        }
        editor.time = view.time.unwrap_or(editor.time);
        editor.playing = view.playing.unwrap_or(editor.playing);
        editor.recording = view.recording.unwrap_or(editor.recording);
        editor.whole = view.whole.unwrap_or(editor.whole);
        editor.ik = view.ik.unwrap_or(editor.ik);
        editor.rate = view.rate.unwrap_or(editor.rate);
        editor.all_bones = view.all_bones.unwrap_or(editor.all_bones);
        if let Some(also) = view.also {
            editor.also = also;
        }
        editor.clock = std::time::Instant::now();
        self.refresh_animation()
    }

    /// Whether a clip was opened since the last time: its window comes up.
    pub(crate) fn take_animation_request(&mut self) -> bool {
        std::mem::take(&mut self.animation_asked)
    }

    /// Go on with the clip while it plays, and take over changes of the
    /// scene. Returns whether it plays.
    pub(crate) fn animation_tick(&mut self) -> bool {
        let Some(editor) = &mut self.animation else {
            return false;
        };
        if self.play.is_some() {
            editor.playing = false;
            return false;
        }
        let now = std::time::Instant::now();
        let passed = now.duration_since(editor.clock).as_secs_f32().min(0.1);
        editor.clock = now;
        let playing = editor.playing;
        if playing {
            let duration = editor
                .stage
                .as_ref()
                .map_or(0.0, |stage| stage.bound.duration());
            editor.time = if duration > 0.0 {
                (editor.time + passed).rem_euclid(duration)
            } else {
                0.0
            };
        }
        let current = editor.stage.as_ref();
        let old = current.is_none_or(|stage| stage.revision != self.revision);
        // The game that has ended showed its own places.
        if playing || old || self.live_transforms.is_empty() {
            if let Err(error) = self.refresh_animation() {
                self.log(LogLevel::Warning, "animation", error.0, None, None);
                let _ = self.open_animation(None);
            }
        }
        playing
    }

    /// Local places of what the open clip moves, for the Scene view; None:
    /// no clip is open, or a game runs.
    pub(crate) fn animation_pose(&self) -> Option<BTreeMap<u32, Mat4>> {
        let stage = self.animation.as_ref()?.stage.as_ref()?;
        let nodes = stage.nodes.iter().enumerate().skip(1);
        self.play.is_none().then(|| {
            nodes
                .filter_map(|(at, id)| Some((*id, stage.pose.local(at)?)))
                .collect()
        })
    }

    /// Another number whenever the pose of [`Self::animation_pose`] is.
    pub(crate) fn pose_version(&self) -> u64 {
        self.pose_version
    }

    /// Bones to draw, as pairs of objects, and the ends of the limbs.
    pub(crate) fn animation_bones(&self) -> Option<(Vec<[u32; 2]>, Vec<u32>)> {
        let editor = self.animation.as_ref().filter(|_| self.play.is_none())?;
        let stage = editor.stage.as_ref()?;
        let nodes = stage.rig.nodes().iter().enumerate();
        let pairs = nodes
            .filter_map(|(at, node)| Some([node.parent.filter(|up| *up > 0)?, at]))
            .map(|pair| pair.map(|at| stage.nodes[at]))
            .collect();
        let ends = stage.limbs.iter().map(|limb| stage.nodes[limb[2]]);
        Some((pairs, ends.filter(|_| editor.ik).collect()))
    }

    /// Bring the stage up to date with the scene, the clip and the time.
    fn refresh_animation(&mut self) -> Result<()> {
        let Some(mut editor) = self.animation.take() else {
            return Ok(());
        };
        let result = self.pose_editor(&mut editor);
        if result.is_ok() {
            if let Some(stage) = editor.stage.as_ref().filter(|_| self.play.is_none()) {
                self.live_transforms = (1..stage.nodes.len())
                    .map(|at| {
                        let (translation, rotation, scale) = stage.local(at);
                        let transform = Transform {
                            translation: translation.to_array(),
                            rotation: <[f32; 3]>::from(rotation.to_euler(glam::EulerRot::XYZ)),
                            scale: scale.to_array(),
                        };
                        (stage.nodes[at], transform)
                    })
                    .collect();
            }
        }
        self.animation = Some(editor);
        self.pose_version += 1;
        result
    }

    fn pose_editor(&self, editor: &mut ClipEditor) -> Result<()> {
        let told = |error: String| Error(format!("{}: {error}", editor.clip));
        let clip = self.clip(&editor.clip).map_err(told)?;
        let known = editor.stage.take();
        let known = known.filter(|stage| stage.revision == self.revision);
        let mut stage = match known {
            Some(stage) => stage,
            None => {
                let settings = self.animator_settings(editor.root)?;
                if !settings.clips.contains(&editor.clip) {
                    return Err(Error(format!("the Animator has no clip {}", editor.clip)));
                }
                let avatar = settings.avatar.as_deref();
                let avatar = avatar
                    .map(|path| axiom_project::load_avatar(&self.root, path))
                    .transpose()?;
                let others: BTreeSet<u32> = self.project.animators.players().into_keys().collect();
                let (rig, nodes) =
                    axiom_game::animators::rig(&self.project.scene, editor.root, &others)?;
                Stage {
                    revision: self.revision,
                    limbs: Body::of(&rig, avatar.as_deref()).limbs().collect(),
                    bound: BoundClip::bind_avatar(clip.clone(), &rig, avatar.as_deref()),
                    pose: Pose::new(&rig),
                    avatar,
                    rig,
                    nodes,
                }
            }
        };
        if !Arc::ptr_eq(stage.bound.clip(), &clip) {
            stage.bound = stage.bind(clip);
        }
        stage
            .pose
            .evaluate(&stage.rig, Some(&stage.bound), editor.time);
        editor.stage = Some(stage);
        Ok(())
    }

    /// Whether moving the object records into the open clip; an error when
    /// it is part of what the clip moves and recording is off.
    pub(super) fn records(&self, id: u32) -> Result<bool> {
        let Some(editor) = self.animation.as_ref().filter(|_| self.play.is_none()) else {
            return Ok(false);
        };
        let place = editor.stage.as_ref().and_then(|stage| stage.place(id));
        if place.is_none_or(|place| place == 0) {
            return Ok(false);
        }
        if !editor.recording {
            return Err(Error(
                "the clip shows this object: turn recording on in the Animation window, or close the clip to change the scene".into(),
            ));
        }
        Ok(true)
    }

    /// Give a node under the Animator another place in the open clip: a key
    /// at the time shown, or a change of the whole clip.
    pub fn pose_node(&mut self, id: u32, transform: Transform) -> Result<()> {
        self.refresh_animation()?;
        let matrix = transform.matrix()?;
        let editor = self.animation.as_ref().ok_or_else(closed)?;
        let stage = editor.stage.as_ref().ok_or_else(closed)?;
        let place = stage.place(id).filter(|place| *place > 0);
        let node = place.ok_or_else(|| {
            Error(format!(
                "object {id} is not under the Animator of the open clip"
            ))
        })?;
        let (place, turn, size) = stage.local(node);
        let (scale, rotation, translation) = matrix.to_scale_rotation_translation();
        let mut edits = Vec::new();
        let moved = place.distance(translation) > 1e-5;
        let limb = stage.limbs.iter().find(|limb| limb[2] == node);
        match limb.filter(|_| editor.ik && moved) {
            Some(limb) => {
                let parent = stage.rig.nodes()[node].parent.unwrap_or(0);
                let goal = stage.pose.matrices()[parent] * matrix;
                let turns = edit::reach(&stage.rig, &stage.pose, *limb, goal)
                    .ok_or_else(|| Error("the limb cannot reach there".into()))?;
                edits.extend(limb.iter().zip(turns).map(|(node, to)| Edit {
                    node: *node,
                    from: Change::Rotation(stage.local(*node).1),
                    to: Change::Rotation(to),
                }));
            }
            None => {
                if moved {
                    edits.push(Edit {
                        node,
                        from: Change::Translation(place),
                        to: Change::Translation(translation),
                    });
                }
                if turned(turn, rotation) {
                    edits.push(Edit {
                        node,
                        from: Change::Rotation(turn),
                        to: Change::Rotation(rotation),
                    });
                }
            }
        }
        if size.distance(scale) > 1e-5 {
            edits.push(Edit {
                node,
                from: Change::Scale(size),
                to: Change::Scale(scale),
            });
        }
        self.apply_edits(&edits)
    }

    /// [`Self::pose_node`] for several, one after another.
    pub(super) fn pose_nodes(&mut self, items: Vec<(u32, Transform)>) -> Result<()> {
        self.one_step(|session| {
            let mut items = items.into_iter();
            items.try_for_each(|(id, transform)| session.pose_node(id, transform))
        })
    }

    /// Several changes of clips as one step to undo, unless they are part of
    /// a drag already.
    fn one_step<T>(&mut self, change: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let drag = self.history.grouping;
        if !drag {
            self.begin_edit_group();
        }
        let result = change(self);
        if !drag {
            self.end_edit_group();
        }
        let shown = self.refresh_animation();
        result.and_then(|value| shown.map(|()| value))
    }

    fn apply_edits(&mut self, edits: &[Edit]) -> Result<()> {
        if edits.is_empty() {
            return Ok(());
        }
        let editor = self.animation.as_ref().ok_or_else(closed)?;
        let (whole, time) = (editor.whole, editor.time);
        let mut paths = vec![editor.clip.clone()];
        if whole {
            let own = self.animator_settings(editor.root)?.clips;
            let also = editor.also.iter();
            let also = also.filter(|path| own.contains(path) && **path != editor.clip);
            paths.extend(also.cloned());
        }
        // Nothing is changed when one of them cannot be.
        for path in &paths {
            self.own_clip(path)?;
        }
        self.one_step(|session| {
            for path in &paths {
                let bound = session.own_clip(path)?;
                let editor = session.animation.as_ref().ok_or_else(closed)?;
                let stage = editor.stage.as_ref().ok_or_else(closed)?;
                let mut clip = (**bound.clip()).clone();
                for edit in edits {
                    let bone = stage.path(&bound, edit.node);
                    if !whole {
                        edit::set_key(&mut clip, &bone, time, &edit.to);
                        continue;
                    }
                    let property = edit.to.property();
                    let mut channels = clip.channels.iter();
                    if !channels.any(|own| own.path == bone && own.property == property) {
                        // This clip leaves the bone as it stands.
                        let rest = &stage.rig.nodes()[edit.node];
                        let rest = match property {
                            Property::Translation => Change::Translation(rest.translation),
                            Property::Rotation => Change::Rotation(rest.rotation),
                            Property::Scale => Change::Scale(rest.scale),
                        };
                        edit::set_key(&mut clip, &bone, 0.0, &rest);
                    }
                    edit::shift(&mut clip, &bone, &edit.from, &edit.to);
                }
                let times = if whole {
                    edit::key_times(&clip)
                } else {
                    vec![time]
                };
                let clip = session.held(clip, &times)?;
                session.change_clip(path, clip)?;
            }
            Ok(())
        })
    }

    /// A clip bound to the bones of the open Animator; an error when it is
    /// one of another skeleton.
    fn own_clip(&self, path: &str) -> Result<BoundClip> {
        let editor = self.animation.as_ref().ok_or_else(closed)?;
        let stage = editor.stage.as_ref().ok_or_else(closed)?;
        let clip = self.clip(path).map_err(Error)?;
        let name = clip.name.clone();
        let bound = stage.bind(clip);
        if bound.retargeted() {
            return Err(Error(format!(
                "the clip {name} was made for another skeleton: save a copy for this one to edit it"
            )));
        }
        Ok(bound)
    }

    /// The clip with the held hands and feet at their objects at `times`.
    fn held(&self, clip: ModelClip, times: &[f32]) -> Result<ModelClip> {
        let editor = self.animation.as_ref().ok_or_else(closed)?;
        let stage = editor.stage.as_ref().ok_or_else(closed)?;
        let mut clip = clip;
        for pin in &editor.pins {
            let end = stage.place(pin.end);
            let limb = end.and_then(|end| stage.limbs.iter().find(|limb| limb[2] == end));
            let Some(limb) = limb else {
                continue;
            };
            let anchor = match stage.place(pin.target) {
                Some(node) => Anchor::Node {
                    node,
                    offset: pin.offset,
                },
                None => match self.seen_from(editor.root, pin.target) {
                    Some(place) => Anchor::Fixed(place * pin.offset),
                    None => continue,
                },
            };
            let bound = stage.bind(Arc::new(clip.clone()));
            for (time, turns) in edit::hold(&stage.rig, &bound, *limb, &anchor, times) {
                for (node, turn) in limb.iter().zip(turns) {
                    let path = stage.path(&bound, *node);
                    edit::set_key(&mut clip, &path, time, &Change::Rotation(turn));
                }
            }
        }
        Ok(clip)
    }

    /// Where an object of the scene is, seen from another.
    fn seen_from(&self, from: u32, id: u32) -> Option<Mat4> {
        let world = |id: u32| {
            let mut at = Some(id);
            let mut world = Mat4::IDENTITY;
            for _ in 0..=axiom_scene::MAX_NODES {
                let Some(id) = at else {
                    return Some(world);
                };
                let mut nodes = self.project.scene.nodes.iter();
                let node = nodes.find(|node| node.id == id)?;
                world = node.transform.matrix().ok()? * world;
                at = node.parent;
            }
            None
        };
        let place = world(from)?.inverse() * world(id)?;
        place.is_finite().then_some(place)
    }

    /// Hold a hand or a foot at an object, as it is now, or let it go.
    pub fn pin_bone(&mut self, end: u32, target: Option<u32>) -> Result<()> {
        self.refresh_animation()?;
        let editor = self.animation.as_ref().ok_or_else(closed)?;
        let stage = editor.stage.as_ref().ok_or_else(closed)?;
        let pin = match target {
            None => None,
            Some(target) => {
                let place = stage.place(end);
                let limb = place.and_then(|end| stage.limbs.iter().find(|limb| limb[2] == end));
                let limb = limb.ok_or_else(|| {
                    Error(
                        "only a hand or a foot can be held; name them in the avatar of the model"
                            .into(),
                    )
                })?;
                let at = match stage.place(target) {
                    Some(node) if stage.under(node, limb[0]) => {
                        return Err(Error(
                            "the object hangs on this very arm or leg: hold it at something else"
                                .into(),
                        ));
                    }
                    Some(node) => stage.pose.matrices()[node],
                    None => self
                        .seen_from(editor.root, target)
                        .ok_or_else(|| Error(format!("no object {target}")))?,
                };
                let offset = at.inverse() * stage.pose.matrices()[limb[2]];
                if !offset.is_finite() {
                    return Err(Error("the object has no size to hold something at".into()));
                }
                Some(Pin {
                    end,
                    target,
                    offset,
                })
            }
        };
        let editor = self.animation.as_mut().ok_or_else(closed)?;
        editor.pins.retain(|pin| pin.end != end);
        editor.pins.extend(pin);
        Ok(())
    }

    /// Put the held hands and feet to their objects in all of the clip.
    pub fn apply_pins(&mut self) -> Result<()> {
        self.refresh_animation()?;
        let editor = self.animation.as_ref().ok_or_else(closed)?;
        let path = editor.clip.clone();
        let bound = self.own_clip(&path)?;
        let clip = (**bound.clip()).clone();
        let times = edit::key_times(&clip);
        let clip = self.held(clip, &times)?;
        self.one_step(|session| session.change_clip(&path, clip))
    }

    /// Add, move, copy or delete keys of the open clip. `by`: seconds.
    pub fn edit_keys(&mut self, action: KeyAction, keys: &[KeyPlace], by: f32) -> Result<()> {
        if !by.is_finite() || by.abs() > 3600.0 {
            return Err(Error("keys move at most 3600 seconds".into()));
        }
        self.refresh_animation()?;
        let editor = self.animation.as_ref().ok_or_else(closed)?;
        let stage = editor.stage.as_ref().ok_or_else(closed)?;
        let path = editor.clip.clone();
        let bound = self.own_clip(&path)?;
        let mut clip = (**bound.clip()).clone();
        let mut places = Vec::new();
        for (id, time) in keys {
            if *id == editor.root {
                // Everything the clip moves.
                let moved = (1..stage.nodes.len()).filter_map(|node| {
                    let path = bound.path_of(node)?.to_owned();
                    Some((node, path, *time))
                });
                places.extend(moved);
                if action != KeyAction::Add {
                    let known = |path: &str| {
                        (1..stage.nodes.len()).any(|node| bound.path_of(node) == Some(path))
                    };
                    let values = clip.values.iter().map(|own| &own.path);
                    let only: BTreeSet<&String> = values.filter(|path| !known(path)).collect();
                    places.extend(only.into_iter().map(|path| (0, path.clone(), *time)));
                }
                continue;
            }
            let node = stage.place(*id).filter(|node| *node > 0);
            let node = node.ok_or_else(|| {
                Error(format!(
                    "object {id} is not under the Animator of the open clip"
                ))
            })?;
            places.push((node, stage.path(&bound, node), *time));
            let values = stage.value_path(&bound, node);
            if action != KeyAction::Add && values != stage.path(&bound, node) {
                places.push((node, values, *time));
            }
        }
        let named: Vec<edit::Key<'_>> = places
            .iter()
            .map(|(_, path, time)| (path.as_str(), *time))
            .collect();
        match action {
            KeyAction::Add => {
                for (node, path, time) in &places {
                    let mut pose = Pose::new(&stage.rig);
                    pose.evaluate(&stage.rig, Some(&bound), *time);
                    let local = pose.local(*node).unwrap_or(Mat4::IDENTITY);
                    let (scale, rotation, translation) = local.to_scale_rotation_translation();
                    let all = [
                        Change::Rotation(rotation),
                        Change::Translation(translation),
                        Change::Scale(scale),
                    ];
                    let has = |change: &Change| {
                        let mut channels = bound.clip().channels.iter();
                        channels.any(|own| own.path == *path && own.property == change.property())
                    };
                    let moved = all.iter().any(has);
                    for change in &all {
                        if has(change) || !moved && change.property() == Property::Rotation {
                            edit::set_key(&mut clip, path, *time, change);
                        }
                    }
                }
            }
            KeyAction::Move => drop(edit::move_keys(&mut clip, &named, by)),
            KeyAction::Copy => drop(edit::copy_keys(&mut clip, &named, by)),
            KeyAction::Delete => drop(edit::delete_keys(&mut clip, &named)),
        }
        self.one_step(|session| session.change_clip(&path, clip))
    }

    pub fn set_animation_length(&mut self, seconds: f32) -> Result<()> {
        if !seconds.is_finite() || !(0.01..=3600.0).contains(&seconds) {
            return Err(Error("a clip lasts 0.01 to 3600 seconds".into()));
        }
        let editor = self.animation.as_ref().ok_or_else(closed)?;
        let path = editor.clip.clone();
        let mut clip = (*self.clip(&path).map_err(Error)?).clone();
        edit::set_duration(&mut clip, seconds);
        self.one_step(|session| session.change_clip(&path, clip))
    }

    /// Whether the open clip repeats; None: as the Animator is set.
    pub fn set_animation_looping(&mut self, looping: Option<bool>) -> Result<()> {
        let editor = self.animation.as_ref().ok_or_else(closed)?;
        let path = editor.clip.clone();
        let mut clip = (*self.clip(&path).map_err(Error)?).clone();
        clip.looping = looping;
        self.one_step(|session| session.change_clip(&path, clip))
    }

    /// The events of the open clip, all of them.
    pub fn set_animation_events(&mut self, mut events: Vec<ClipEvent>) -> Result<()> {
        let editor = self.animation.as_ref().ok_or_else(closed)?;
        let path = editor.clip.clone();
        let mut clip = (*self.clip(&path).map_err(Error)?).clone();
        events.sort_by(|a, b| a.time.total_cmp(&b.time));
        clip.events = events;
        self.one_step(|session| session.change_clip(&path, clip))
    }

    /// A key of the open clip for something of an object besides its place:
    /// a colour, a lamp, a shape. `time`: None is the time shown.
    pub fn set_animation_value(
        &mut self,
        id: u32,
        property: &ClipValue,
        value: &[f32],
        time: Option<f32>,
    ) -> Result<()> {
        let count = property.count();
        if value.len() != count || value.iter().any(|value| !value.is_finite()) {
            return Err(Error(format!("the value takes {count} numbers")));
        }
        let mut whole = [0.0; 4];
        whole[..count].copy_from_slice(value);
        let has = self.value_now(id, property)?.is_some();
        self.change_values(id, time, |clip, path, time| {
            if !has {
                return Err(Error(format!(
                    "the object has nothing that {} could change: no such component or shape",
                    value_name(property)
                )));
            }
            edit::set_value(clip, path, property, time, whole);
            Ok(())
        })
    }

    /// Take a key of such a value away; `all`: every one it has.
    pub fn remove_animation_value(
        &mut self,
        id: u32,
        property: &ClipValue,
        time: Option<f32>,
        all: bool,
    ) -> Result<()> {
        self.change_values(id, time, |clip, path, time| {
            let at = (!all).then_some(time);
            if !edit::delete_value(clip, path, property, at) {
                return Err(Error("the clip has no such key".into()));
            }
            Ok(())
        })
    }

    fn change_values(
        &mut self,
        id: u32,
        time: Option<f32>,
        change: impl FnOnce(&mut ModelClip, &str, f32) -> Result<()>,
    ) -> Result<()> {
        self.refresh_animation()?;
        let editor = self.animation.as_ref().ok_or_else(closed)?;
        let stage = editor.stage.as_ref().ok_or_else(closed)?;
        let time = time.unwrap_or(editor.time);
        if !(0.0..=3600.0).contains(&time) {
            return Err(Error("a key is at 0 to 3600 seconds".into()));
        }
        let path = editor.clip.clone();
        let bound = self.own_clip(&path)?;
        let node = stage.place(id).ok_or_else(|| {
            Error(format!(
                "object {id} is not under the Animator of the open clip"
            ))
        })?;
        let mut clip = (**bound.clip()).clone();
        change(&mut clip, &stage.value_path(&bound, node), time)?;
        self.one_step(|session| session.change_clip(&path, clip))
    }

    /// Something of an object a clip can change, as the scene has it; None:
    /// the object has no such thing.
    fn value_now(&self, id: u32, property: &ClipValue) -> Result<Option<[f32; 4]>> {
        Ok(self
            .values_of(id)?
            .into_iter()
            .find(|(own, _)| own == property)
            .map(|(_, value)| value))
    }

    /// All a clip can change of an object besides its place.
    fn values_of(&self, id: u32) -> Result<Vec<(ClipValue, [f32; 4])>> {
        let project = &self.project;
        let mut nodes = project.scene.nodes.iter();
        let node = nodes.find(|node| node.id == id);
        let node = node.ok_or_else(|| Error(format!("no object {id}")))?;
        let one = |value: f32| [value, 0.0, 0.0, 0.0];
        let active = !project.inactive.contains(&id);
        let mut all = vec![(ClipValue::Active, one(f32::from(u8::from(active))))];
        let ui = &project.ui;
        let paint = ui.images.get(&id).map(|own| own.color);
        let paint = paint.or_else(|| ui.raw_images.get(&id).map(|own| own.color));
        let paint = paint.or_else(|| ui.texts.get(&id).map(|own| own.color));
        if let Some(color) = paint {
            all.push((ClipValue::Color, color));
        }
        let group = ui.canvas_groups.get(&id).map(|group| group.alpha);
        if let Some(alpha) = group.or(paint.map(|color| color[3])) {
            all.push((ClipValue::Alpha, one(alpha)));
        }
        if let Some(light) = project.lights.components.get(&id) {
            all.push((ClipValue::Light, one(light.intensity)));
        }
        if let Some(path) = &node.asset {
            if paint.is_none() {
                all.push((ClipValue::Color, [1.0; 4]));
            }
            all.push((ClipValue::Emission, [0.0; 4]));
            let own = project.meshes.shapes.get(&id);
            for (name, weight) in crate::project_commands::shapes_of(&self.root, path) {
                let weight = own
                    .and_then(|own| own.get(&name))
                    .copied()
                    .unwrap_or(weight);
                all.push((ClipValue::Shape(name), one(weight)));
            }
        }
        Ok(all)
    }

    /// What the open clip makes of objects besides their places, for the
    /// Scene view.
    pub(crate) fn animation_values(&self) -> BTreeMap<(u32, ClipValue), [f32; 4]> {
        let editor = self.animation.as_ref().filter(|_| self.play.is_none());
        let stage = editor.and_then(|editor| Some((editor, editor.stage.as_ref()?)));
        let Some((editor, stage)) = stage else {
            return BTreeMap::new();
        };
        let values = stage.bound.clip().values.iter();
        values
            .filter_map(|own| {
                let id = stage.nodes[stage.holder(own)?];
                Some(((id, own.property.clone()), own.at(editor.time)))
            })
            .collect()
    }

    /// Take over another state of a clip, with a step to undo it.
    fn change_clip(&mut self, path: &str, clip: ModelClip) -> Result<()> {
        clip.validate()?;
        let before = self.clip(path).map_err(Error)?;
        if *before == clip {
            return Ok(());
        }
        self.clip_saved
            .entry(path.to_owned())
            .or_insert_with(|| before.clone());
        let history = &mut self.history;
        let step = history.undo.last_mut();
        match step.filter(|_| history.grouping && history.grouped) {
            Some(Step::Clips(clips)) => {
                if !clips.iter().any(|(known, _)| known == path) {
                    clips.push((path.to_owned(), before));
                }
            }
            _ => history.record(Step::Clips(vec![(path.to_owned(), before)])),
        }
        self.history.redo.clear();
        self.put_clip(path, Arc::new(clip));
        Ok(())
    }

    fn put_clip(&mut self, path: &str, clip: Arc<ModelClip>) {
        self.clip_edits.insert(path.to_owned(), clip);
        self.clip_version += 1;
        if let Ok(mut reports) = self.animator_reports.lock() {
            *reports = None;
        }
    }

    /// Put clips back (undo, redo); returns what they were.
    pub(super) fn swap_clips(
        &mut self,
        clips: Vec<(String, Arc<ModelClip>)>,
    ) -> Vec<(String, Arc<ModelClip>)> {
        let mut before = Vec::new();
        for (path, clip) in clips {
            if let Ok(now) = self.clip(&path) {
                before.push((path.clone(), now));
            }
            self.put_clip(&path, clip);
        }
        if let Err(error) = self.refresh_animation() {
            self.log(LogLevel::Warning, "animation", error.0, None, None);
        }
        before
    }

    /// Another number whenever a clip was changed, and the changed ones, for
    /// the running game.
    pub(crate) fn clip_changes(&self) -> (u64, &BTreeMap<String, Arc<ModelClip>>) {
        (self.clip_version, &self.clip_edits)
    }

    /// Clips with changes that are not in their files.
    pub fn unsaved_clips(&self) -> Vec<String> {
        let edits = self.clip_edits.iter();
        edits
            .filter(|(path, clip)| {
                let saved = self.clip_saved.get(*path);
                saved.is_none_or(|saved| !Arc::ptr_eq(saved, clip) && **saved != ***clip)
            })
            .map(|(path, _)| path.clone())
            .collect()
    }

    /// Write a changed clip to its file.
    pub fn save_clip(&mut self, path: &str) -> Result<()> {
        let clip = self.clip(path).map_err(Error)?;
        let file = axiom_assets::resolve_file(&self.root, Path::new(path))?;
        write_clip(&file, &clip)?;
        self.clip_saved.insert(path.to_owned(), clip);
        self.forget_clip(path);
        if is_imported_clip(&self.root, path) {
            let text = format!(
                "{path}: клип создан импортом модели, повторный импорт его затрёт. Сохраните копию в окне «Анимация»"
            );
            self.log(
                LogLevel::Warning,
                "animation",
                text,
                Some(path.into()),
                None,
            );
        }
        Ok(())
    }

    /// With the scene all changed clips are saved.
    pub(super) fn save_clips(&mut self) -> Result<()> {
        for path in self.unsaved_clips() {
            self.save_clip(&path)?;
        }
        Ok(())
    }

    fn forget_clip(&mut self, path: &str) {
        if let Ok(mut cache) = self.clip_cache.lock() {
            cache.remove(path);
        }
        self.files_changed();
    }

    /// Clips whose files were made anew by an import.
    pub(crate) fn drop_clips(&mut self, folder: &str) {
        let inside = |path: &String| path.starts_with(&format!("{folder}/"));
        self.clip_edits.retain(|path, _| !inside(path));
        self.clip_saved.retain(|path, _| !inside(path));
        self.clip_version += 1;
        let _ = self.refresh_animation();
    }

    /// Save the open clip as another file and go on with that. With
    /// `replace` it takes the place of the old one in the Animator, under
    /// the same name for scripts; else it comes beside it, called like its
    /// file. The old file stays as it was. A clip of another skeleton
    /// becomes one of this.
    pub fn save_animation_as(&mut self, to: Option<String>, replace: bool) -> Result<String> {
        self.refresh_animation()?;
        let editor = self.animation.as_ref().ok_or_else(closed)?;
        let stage = editor.stage.as_ref().ok_or_else(closed)?;
        let (root, from) = (editor.root, editor.clip.clone());
        let bound = &stage.bound;
        let mut clip = if bound.retargeted() {
            edit::bake(&stage.rig, bound, BAKE_RATE)
        } else {
            (**bound.clip()).clone()
        };
        // The new file may lie away from the avatar the old one was with.
        if let Some(avatar) = clip.avatar.take() {
            clip.skeleton = avatar.skeleton.clone();
        }
        let to = match to {
            Some(to) => to,
            None => self.free_clip_path(&from, &clip.name),
        };
        let stem = to.rsplit('/').next().unwrap_or(&to);
        let stem = stem.trim_end_matches(".aanim").to_owned();
        if !replace {
            clip.name = stem;
        }
        self.write_new_clip(&to, &clip)?;
        let mut settings = self.animator_settings(root)?;
        let place = settings.clips.iter().position(|path| *path == from);
        match place.filter(|_| replace) {
            Some(place) => settings.clips[place] = to.clone(),
            None => settings.clips.push(to.clone()),
        }
        self.set_animator(root, Some(settings))?;
        if let Some(saved) = self.clip_saved.get(&from).cloned() {
            self.put_clip(&from, saved);
        }
        self.open_animation(Some((root, Some(to.clone()))))?;
        Ok(to)
    }

    fn write_new_clip(&mut self, path: &str, clip: &ModelClip) -> Result<()> {
        if !axiom_game::animators::valid_clip_path(path) {
            return Err(Error(format!(
                "{path} must be an .aanim file under the project"
            )));
        }
        let file = self.root.join(path);
        if file.exists() {
            return Err(Error(format!("{path} already exists")));
        }
        if let Some(folder) = file.parent() {
            std::fs::create_dir_all(folder).map_err(|error| Error(error.to_string()))?;
            let real = folder
                .canonicalize()
                .map_err(|error| Error(error.to_string()))?;
            if !real.starts_with(&self.root) {
                return Err(Error(format!("{path} is outside of the project")));
            }
        }
        write_clip(&file, clip)?;
        self.clip_edits.remove(path);
        self.clip_saved.remove(path);
        self.forget_clip(path);
        Ok(())
    }

    /// A free name for a copy: beside the folder of the model, which an
    /// import makes anew.
    fn free_clip_path(&self, from: &str, name: &str) -> String {
        let folder = from.rsplit_once('/').map_or("", |(folder, _)| folder);
        let (folder, model) = match folder.rsplit_once('/') {
            _ if !is_imported_clip(&self.root, from) => (folder, ""),
            Some((above, model)) => (above, model),
            None => ("", folder),
        };
        let clean = |text: &str| -> String {
            let kept = |c: char| {
                if c.is_alphanumeric() || " -_".contains(c) {
                    c
                } else {
                    '_'
                }
            };
            text.chars().take(64).map(kept).collect()
        };
        let name = clean(name);
        let base = if model == name {
            name
        } else {
            format!("{model} {name}")
        };
        let base = base.trim();
        let folder = if folder.is_empty() {
            String::new()
        } else {
            format!("{folder}/")
        };
        let names = std::iter::once(format!("{folder}{base}.aanim"))
            .chain((2..).map(|at| format!("{folder}{base} {at}.aanim")));
        names
            .into_iter()
            .find(|path| !self.root.join(path).exists())
            .unwrap_or_default()
    }

    /// A new clip without keys for the Animator on `id` (made when there is
    /// none), open in the window.
    pub fn new_animation(&mut self, id: u32, path: Option<String>, seconds: f32) -> Result<String> {
        if !seconds.is_finite() || !(0.01..=3600.0).contains(&seconds) {
            return Err(Error("a clip lasts 0.01 to 3600 seconds".into()));
        }
        if !self.project.scene.nodes.iter().any(|node| node.id == id) {
            return Err(Error(format!("no object {id}")));
        }
        let known = self.project.animators.components.get(&id).cloned();
        let mut settings = known.unwrap_or_default();
        let path = path.unwrap_or_else(|| self.free_clip_path("Animations/", "New clip"));
        let name = path.rsplit('/').next().unwrap_or(&path);
        let others: BTreeSet<u32> = self.project.animators.players().into_keys().collect();
        let (rig, _) = axiom_game::animators::rig(&self.project.scene, id, &others)?;
        let mut skeleton = edit::skeleton(&rig);
        if let Some(avatar) = &settings.avatar {
            skeleton = axiom_project::load_avatar(&self.root, avatar)?
                .skeleton
                .clone();
        }
        let clip = ModelClip {
            version: axiom_animation::model::MODEL_CLIP_VERSION,
            name: name.trim_end_matches(".aanim").to_owned(),
            duration: seconds,
            channels: Vec::new(),
            skeleton,
            avatar: None,
            ..Default::default()
        };
        clip.validate()?;
        self.write_new_clip(&path, &clip)?;
        settings.clips.push(path.clone());
        self.set_animator(id, Some(settings))?;
        self.open_animation(Some((id, Some(path.clone()))))?;
        self.set_animation_view(AnimationView {
            time: Some(0.0),
            recording: Some(true),
            ..Default::default()
        })?;
        Ok(path)
    }

    /// Give up the changes of the open clip since it was saved (can be
    /// undone).
    pub fn revert_animation(&mut self) -> Result<()> {
        let editor = self.animation.as_ref().ok_or_else(closed)?;
        let path = editor.clip.clone();
        match self.clip_saved.get(&path).cloned() {
            Some(saved) => self.one_step(|session| session.change_clip(&path, (*saved).clone())),
            None => Ok(()),
        }
    }

    /// What the Animation window shows.
    pub fn animation_context(&self) -> Value {
        let name = |id: u32| {
            let mut nodes = self.project.scene.nodes.iter();
            nodes
                .find(|node| node.id == id)
                .map(|node| node.name.clone())
        };
        let selected = self.selected();
        // The Animator of the selection, to open it.
        let animators = &self.project.animators.components;
        let mut near = selected;
        while let Some(id) = near.filter(|id| !animators.contains_key(id)) {
            let mut nodes = self.project.scene.nodes.iter();
            near = nodes
                .find(|node| node.id == id)
                .and_then(|node| node.parent);
        }
        let unsaved = self.unsaved_clips();
        let clips = |id: u32| -> Vec<Value> {
            let paths = animators.get(&id).map(|settings| settings.clips.iter());
            let paths = paths.into_iter().flatten();
            let clip = |path: &String| {
                let known = self.clip(path);
                json!({
                    "path": path,
                    "name": known.as_ref().ok().map(|clip| clip.name.clone()),
                    "error": known.err(),
                    "changed": unsaved.contains(path),
                })
            };
            paths.map(clip).collect()
        };
        let mut context = json!({
            "open": false,
            "in_game": self.play.is_some(),
            "selected": selected,
            "selected_name": selected.and_then(name),
            "near": near.map(|id| json!({"id": id, "name": name(id), "clips": clips(id)})),
        });
        let Some(editor) = &self.animation else {
            return context;
        };
        let Some(stage) = &editor.stage else {
            return context;
        };
        let clip = stage.bound.clip();
        let mut rows: BTreeMap<usize, Vec<f32>> = BTreeMap::new();
        for node in 1..stage.nodes.len() {
            let path = stage.bound.path_of(node);
            let changed = clip
                .values
                .iter()
                .any(|own| stage.holder(own) == Some(node));
            if path.is_none() && !changed {
                continue;
            }
            let channels = clip.channels.iter();
            let channels = channels.filter(|channel| Some(channel.path.as_str()) == path);
            let values = clip.values.iter();
            let values = values.filter(|own| stage.holder(own) == Some(node));
            let mut times: Vec<f32> = channels
                .flat_map(|own| &own.times)
                .chain(values.flat_map(|own| &own.times))
                .copied()
                .collect();
            times.sort_by(f32::total_cmp);
            times.dedup_by(|a, b| (*a - *b).abs() < edit::SAME_TIME);
            rows.insert(node, times);
        }
        let moved = rows.len();
        let shown = |node: &usize| editor.all_bones || self.selection.contains(&stage.nodes[*node]);
        let rows: Vec<Value> = (1..stage.nodes.len())
            .filter(shown)
            .map(|node| {
                let round = |time: &f32| f64::from((time * 1e4).round()) / 1e4;
                let times = rows.get(&node).map(|times| times.iter().map(round).collect());
                let times: Vec<f64> = times.unwrap_or_default();
                json!({"id": stage.nodes[node], "name": stage.rig.nodes()[node].name, "times": times})
            })
            .collect();
        let ends: Vec<Value> = stage
            .limbs
            .iter()
            .map(|limb| {
                let id = stage.nodes[limb[2]];
                let pin = editor.pins.iter().find(|pin| pin.end == id);
                json!({
                    "id": id,
                    "name": name(id),
                    "held": pin.map(|pin| json!({"id": pin.target, "name": name(pin.target)})),
                })
            })
            .collect();
        let cut = |property: &ClipValue, value: [f32; 4]| value[..property.count()].to_vec();
        let values: Vec<Value> = clip
            .values
            .iter()
            .map(|own| {
                let id = stage.holder(own).map(|node| stage.nodes[node]);
                let mut times = own.times.iter();
                json!({
                    "id": id,
                    "name": id.and_then(name).unwrap_or_else(|| own.path.clone()),
                    "property": own.property,
                    "value": cut(&own.property, own.at(editor.time)),
                    "keyed": times.any(|time| (time - editor.time).abs() < edit::SAME_TIME),
                    "keys": own.times.len(),
                })
            })
            .collect();
        // What else of the selected object the clip could change.
        let chosen = selected.filter(|id| stage.place(*id).is_some());
        let can = chosen.and_then(|id| Some((id, self.values_of(id).ok()?)));
        let can: Vec<Value> = can
            .into_iter()
            .flat_map(|(id, all)| all.into_iter().map(move |own| (id, own)))
            .filter(|(id, (property, _))| {
                !clip.values.iter().any(|own| {
                    own.property == *property
                        && stage.holder(own).map(|node| stage.nodes[node]) == Some(*id)
                })
            })
            .map(|(id, (property, value))| {
                json!({"id": id, "value": cut(&property, value), "property": property})
            })
            .collect();
        context["open"] = json!(true);
        let more = json!({
            "id": editor.root,
            "name": name(editor.root),
            "clips": clips(editor.root),
            "clip": editor.clip,
            "clip_name": clip.name,
            "time": editor.time,
            "duration": clip.duration,
            "looping": clip.looping,
            "events": clip.events,
            "values": values,
            "can": can,
            "rate": editor.rate,
            "playing": editor.playing,
            "recording": editor.recording,
            "whole": editor.whole,
            "ik": editor.ik,
            "all_bones": editor.all_bones,
            "also": editor.also,
            "changed": unsaved.contains(&editor.clip),
            "imported": is_imported_clip(&self.root, &editor.clip),
            "foreign": stage.bound.retargeted(),
            "moved": moved,
            "times": edit::key_times(clip),
            "rows": rows,
            "ends": ends,
        });
        if let (Some(context), Value::Object(more)) = (context.as_object_mut(), more) {
            context.extend(more);
        }
        context
    }
}

fn write_clip(file: &Path, clip: &ModelClip) -> Result<()> {
    let bytes = clip.to_json()?;
    let temporary = file.with_extension(format!("aanim.{}.tmp", std::process::id()));
    let written = std::fs::write(&temporary, bytes)
        .and_then(|()| std::fs::rename(&temporary, file))
        .map_err(|error| Error(error.to_string()));
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("axiom-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            Self(root)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const BODY: [(&str, Option<&str>, [f32; 3]); 15] = [
        ("Hips", None, [0.0, 1.0, 0.0]),
        ("Chest", Some("Hips"), [0.0, 0.4, 0.0]),
        ("UpperArm.L", Some("Chest"), [0.2, 0.0, 0.0]),
        ("LowerArm.L", Some("UpperArm.L"), [0.3, 0.0, 0.04]),
        ("Hand.L", Some("LowerArm.L"), [0.25, 0.0, -0.04]),
        ("UpperArm.R", Some("Chest"), [-0.2, 0.0, 0.0]),
        ("LowerArm.R", Some("UpperArm.R"), [-0.3, 0.0, 0.04]),
        ("Hand.R", Some("LowerArm.R"), [-0.25, 0.0, -0.04]),
        ("UpperLeg.L", Some("Hips"), [0.1, 0.0, 0.0]),
        ("LowerLeg.L", Some("UpperLeg.L"), [0.0, -0.45, 0.04]),
        ("Foot.L", Some("LowerLeg.L"), [0.0, -0.45, -0.04]),
        ("UpperLeg.R", Some("Hips"), [-0.1, 0.0, 0.0]),
        ("LowerLeg.R", Some("UpperLeg.R"), [0.0, -0.45, 0.04]),
        ("Foot.R", Some("LowerLeg.R"), [0.0, -0.45, -0.04]),
        ("Gun", Some("Hand.R"), [0.0, 0.0, 0.1]),
    ];

    /// A figure of 65 bones with a gun and its magazine and bolt, and three
    /// clips that move all of them.
    fn session(root: &Path) -> (ProjectSession, BTreeMap<String, u32>) {
        let mut nodes = vec![Node {
            id: 1,
            name: "Man".into(),
            parent: None,
            transform: Transform {
                translation: [2.0, 0.0, 1.0],
                rotation: [0.0, 0.8, 0.0],
                scale: [1.0; 3],
            },
            asset: None,
        }];
        let mut ids = BTreeMap::from([("Man".to_owned(), 1)]);
        let mut add = |name: String, parent: &str, translation: [f32; 3]| {
            let id = nodes.len() as u32 + 1;
            nodes.push(Node {
                id,
                name: name.clone(),
                parent: Some(ids[parent]),
                transform: Transform {
                    translation,
                    ..Default::default()
                },
                asset: None,
            });
            ids.insert(name, id);
        };
        for (name, parent, place) in BODY {
            add(name.into(), parent.unwrap_or("Man"), place);
        }
        add("Magazine".into(), "Gun", [0.0, -0.1, 0.0]);
        add("Bolt".into(), "Gun", [0.0, 0.05, 0.05]);
        add("Grip".into(), "Gun", [0.1, 0.0, 0.05]);
        for at in 0..47 {
            add(
                format!("Finger{at}"),
                ["Hand.L", "Hand.R"][at % 2],
                [0.01 * at as f32, 0.0, 0.0],
            );
        }
        assert_eq!(nodes.len(), 66);
        nodes.push(Node {
            id: 100,
            name: "Rail".into(),
            parent: None,
            transform: Transform {
                translation: [2.2, 1.3, 1.4],
                ..Default::default()
            },
            asset: None,
        });
        let scene = axiom_scene::Scene::new(axiom_scene::Document { version: 1, nodes }).unwrap();
        let mut project = Project::from_scene(root, &scene, None, None).unwrap();
        project
            .empty_nodes
            .extend(ids.values().copied().chain([100]));
        let others = BTreeSet::new();
        let (rig, _) = axiom_game::animators::rig(&project.scene, 1, &others).unwrap();
        std::fs::create_dir_all(root.join("Man")).unwrap();
        std::fs::write(root.join("Man.aprefab"), "{}").unwrap();
        for (at, name) in ["Idle", "Fire", "Reload"].into_iter().enumerate() {
            let times: Vec<f32> = (0..=30).map(|key| key as f32 / 30.0).collect();
            let mut clip = ModelClip {
                version: 1,
                name: name.into(),
                duration: 1.0,
                channels: Vec::new(),
                skeleton: edit::skeleton(&rig),
                avatar: None,
                ..Default::default()
            };
            for node in 1..rig.len() {
                let path = rig.path(node);
                for time in &times {
                    let angle = (time * 6.0 + node as f32).sin() * 0.1 * (at + 1) as f32;
                    let turn = Quat::from_euler(glam::EulerRot::XYZ, angle, -angle, angle * 0.5);
                    edit::set_key(&mut clip, &path, *time, &Change::Rotation(turn));
                    if ["Magazine", "Bolt"].contains(&rig.nodes()[node].name.as_str()) {
                        let place = rig.nodes()[node].translation - Vec3::Y * *time;
                        edit::set_key(&mut clip, &path, *time, &Change::Translation(place));
                    }
                }
            }
            let file = root.join(format!("Man/anim-{at}.aanim"));
            std::fs::write(file, clip.to_json().unwrap()).unwrap();
        }
        let settings = AnimatorSettings {
            clips: (0..3).map(|at| format!("Man/anim-{at}.aanim")).collect(),
            ..Default::default()
        };
        let project = project.stage_animator(1, Some(settings)).unwrap();
        let mut session = ProjectSession::new(root).unwrap();
        session.project = project;
        (session, ids)
    }

    /// Where an object is, from that of the Animator.
    fn place(session: &ProjectSession, id: u32) -> Vec3 {
        let editor = session.animation.as_ref().unwrap();
        let stage = editor.stage.as_ref().unwrap();
        stage.pose.matrices()[stage.place(id).unwrap()]
            .w_axis
            .truncate()
    }

    fn at(session: &mut ProjectSession, time: f32) {
        let view = AnimationView {
            time: Some(time),
            ..Default::default()
        };
        session.set_animation_view(view).unwrap();
    }

    fn record(session: &mut ProjectSession, whole: bool, ik: bool) {
        let view = AnimationView {
            recording: Some(true),
            whole: Some(whole),
            ik: Some(ik),
            ..Default::default()
        };
        session.set_animation_view(view).unwrap();
    }

    fn drag(session: &mut ProjectSession, id: u32, by: [f32; 3], turn: f32) {
        let name = session
            .project
            .scene
            .nodes
            .iter()
            .find(|node| node.id == id);
        let name = name.unwrap().name.clone();
        let mut transform = session.shown_transform(id).unwrap();
        for (value, by) in transform.translation.iter_mut().zip(by) {
            *value += by;
        }
        transform.rotation[1] += turn;
        session.edit_node(id, name, transform).unwrap();
    }

    /// Pull a bone to a place, seen from the Animator.
    fn bring(session: &mut ProjectSession, id: u32, to: Vec3) {
        let editor = session.animation.as_ref().unwrap();
        let stage = editor.stage.as_ref().unwrap();
        let parent = stage.rig.nodes()[stage.place(id).unwrap()].parent.unwrap();
        let local = stage.pose.matrices()[parent].inverse().transform_point3(to);
        let now = Vec3::from(session.shown_transform(id).unwrap().translation);
        drag(session, id, (local - now).to_array(), 0.0);
        assert!(place(session, id).distance(to) < 2e-3);
    }

    fn json_of(session: &ProjectSession, at: usize) -> ModelClip {
        (*session.clip(&format!("Man/anim-{at}.aanim")).unwrap()).clone()
    }

    #[test]
    fn a_whole_clip_is_shifted_undone_saved_and_opened_again() {
        let root = Temp::new("clip-shift");
        let (mut session, ids) = session(&root.0);
        session.open_animation(Some((1, None))).unwrap();
        assert_eq!(session.animation_context()["moved"], 65);
        let scene = session.project.scene.clone();
        // Nothing of the scene is changed by chance while a clip is shown.
        let hand = ids["Hand.R"];
        let transform = session.shown_transform(hand).unwrap();
        let mut moved = transform;
        moved.rotation[0] += 0.5;
        let error = session.edit_node(hand, "Hand.R".into(), moved).unwrap_err();
        assert!(error.0.contains("recording"), "{error}");
        record(&mut session, true, true);
        let also = [1, 2].map(|at| format!("Man/anim-{at}.aanim"));
        session
            .set_animation_view(AnimationView {
                time: Some(0.5),
                also: Some(also.into()),
                ..Default::default()
            })
            .unwrap();
        let before = [0, 1, 2].map(|at| json_of(&session, at));
        // One drag of many steps on a bone, then one of an object in it.
        session.begin_edit_group();
        for _ in 0..5 {
            drag(&mut session, hand, [0.0; 3], 0.1);
        }
        session.end_edit_group();
        drag(&mut session, ids["Magazine"], [0.02, 0.0, 0.0], 0.0);
        assert_eq!(session.project.scene, scene, "the scene stays");
        for (at, before) in before.iter().enumerate() {
            let after = json_of(&session, at);
            let mut changed = 0;
            for (old, new) in before.channels.iter().zip(&after.channels) {
                assert_eq!(old.times, new.times);
                changed += usize::from(old != new);
                for (a, b) in old.values.windows(2).zip(new.values.windows(2)) {
                    let same = if old.property == Property::Rotation {
                        let way = |keys: &[[f32; 4]]| {
                            Quat::from_array(keys[1]) * Quat::from_array(keys[0]).inverse()
                        };
                        way(a).dot(way(b)).abs() > 0.99999
                    } else {
                        let step = |keys: &[[f32; 4]]| {
                            Vec3::from_slice(&keys[1]) - Vec3::from_slice(&keys[0])
                        };
                        step(a).distance(step(b)) < 1e-5
                    };
                    assert!(same, "{} moves otherwise", old.path);
                }
            }
            assert_eq!(changed, 2, "only the hand and the magazine");
        }
        let after = [0, 1, 2].map(|at| json_of(&session, at));
        assert_eq!(session.unsaved_clips().len(), 3);
        assert!(session.is_dirty());
        // The drag is one step.
        assert!(session.undo().unwrap() && session.undo().unwrap());
        assert_eq!([0, 1, 2].map(|at| json_of(&session, at)), before);
        assert!(!session.is_dirty() && !session.can_undo());
        assert!(session.redo().unwrap() && session.redo().unwrap());
        assert_eq!([0, 1, 2].map(|at| json_of(&session, at)), after);
        // Saved and opened anew, the files have the same.
        for path in session.unsaved_clips() {
            session.save_clip(&path).unwrap();
        }
        assert!(!session.is_dirty());
        let warned = |entry: &ConsoleEntry| entry.text.contains("импорт");
        assert!(session.console().any(warned));
        let fresh = ProjectSession::new(&root.0).unwrap();
        for (at, after) in after.iter().enumerate() {
            assert_eq!(json_of(&fresh, at), *after);
        }
        // Undo after saving: not what is in the file.
        assert!(session.undo().unwrap() && session.is_dirty());
    }

    #[test]
    fn keys_are_recorded_and_edited_on_one_frame() {
        let root = Temp::new("clip-keys");
        let (mut session, ids) = session(&root.0);
        session.open_animation(Some((1, None))).unwrap();
        record(&mut session, false, false);
        at(&mut session, 0.5);
        let before = json_of(&session, 0);
        let bolt = ids["Bolt"];
        drag(&mut session, bolt, [0.0, 0.0, 0.3], 0.0);
        let after = json_of(&session, 0);
        let differ = |a: &ModelClip, b: &ModelClip| -> usize {
            let channels = a.channels.iter().zip(&b.channels);
            let keys = channels.flat_map(|(a, b)| a.values.iter().zip(&b.values));
            keys.filter(|(a, b)| a != b).count()
        };
        assert_eq!(differ(&before, &after), 1);
        // Between two keys there is a new one.
        at(&mut session, 0.55);
        drag(&mut session, bolt, [0.0, 0.0, 0.3], 0.0);
        let count = |session: &ProjectSession| {
            let clip = json_of(session, 0);
            let keys = clip.channels.iter().map(|channel| channel.times.len());
            keys.sum::<usize>()
        };
        let all = count(&session);
        assert_eq!(all, 67 * 31 + 1);
        session
            .edit_keys(KeyAction::Delete, &[(bolt, 0.55)], 0.0)
            .unwrap();
        assert_eq!(count(&session), all - 1);
        session
            .edit_keys(KeyAction::Copy, &[(bolt, 0.5)], 1.0)
            .unwrap();
        assert_eq!(session.animation_context()["duration"], 1.5);
        session
            .edit_keys(KeyAction::Move, &[(bolt, 1.5)], 0.25)
            .unwrap();
        session
            .edit_keys(KeyAction::Add, &[(1, 1.25)], 0.0)
            .unwrap();
        assert_eq!(count(&session), all - 1 + 2 + 67);
        session.set_animation_length(1.0).unwrap();
        assert_eq!(count(&session), all - 1);
        let event = |time, name: &str| ClipEvent {
            time,
            name: name.into(),
            value: None,
        };
        let two = vec![event(0.9, "end"), event(0.1, "step")];
        session.set_animation_events(two).unwrap();
        assert_eq!(session.animation_context()["events"][0]["name"], "step");
        for wrong in [event(1.5, "far"), event(0.5, " ")] {
            assert!(session.set_animation_events(vec![wrong]).is_err());
        }
        session.set_animation_looping(Some(false)).unwrap();
        assert_eq!(session.animation_context()["looping"], false);
        assert_eq!(json_of(&session, 0).looping, Some(false));
        for _ in 0..9 {
            assert!(session.undo().unwrap());
        }
        assert_eq!(json_of(&session, 0), before);
        assert!(session
            .edit_keys(KeyAction::Add, &[(100, 0.0)], 0.0)
            .is_err());
        assert!(session.edit_keys(KeyAction::Move, &[], f32::NAN).is_err());
        // Its frame shows in the running game at once, without a restart.
        let mut runtime = session.project.start_game(&root.0).unwrap();
        runtime.advance(axiom_game::FIXED_DT).unwrap();
        let seen = |runtime: &axiom_game::runtime::GameRuntime| {
            runtime.game().node_world(bolt).unwrap().w_axis.truncate()
        };
        let old = seen(&runtime);
        record(&mut session, true, false);
        drag(&mut session, bolt, [0.0, 0.5, 0.0], 0.0);
        let (version, clips) = session.clip_changes();
        assert!(version > 0);
        for (path, clip) in clips {
            runtime.replace_clip(path, clip);
        }
        runtime.advance(axiom_game::FIXED_DT).unwrap();
        assert!((seen(&runtime).distance(old) - 0.5).abs() < 0.05);
    }

    #[test]
    fn hands_are_pulled_and_held() {
        let root = Temp::new("clip-hands");
        let (mut session, ids) = session(&root.0);
        session.open_animation(Some((1, None))).unwrap();
        record(&mut session, false, true);
        at(&mut session, 0.5);
        let (left, right) = (ids["Hand.L"], ids["Hand.R"]);
        let limb = |session: &ProjectSession| {
            let joint = |name: &str| place(session, ids[name]);
            let (a, b, c) = (joint("UpperArm.L"), joint("LowerArm.L"), joint("Hand.L"));
            (a.distance(b), b.distance(c))
        };
        let long = limb(&session);
        let from = place(&session, left);
        let look = |session: &ProjectSession| session.shown_transform(left).unwrap();
        drag(&mut session, left, [-0.1, 0.05, 0.0], 0.0);
        let moved = place(&session, left).distance(from);
        assert!((0.08..0.13).contains(&moved), "{moved}");
        let now = limb(&session);
        assert!((now.0 - long.0).abs() < 1e-3 && (now.1 - long.1).abs() < 1e-3);
        assert!(
            Vec3::from(look(&session).translation).distance(Vec3::new(0.25, 0.0, -0.04)) < 1e-3
        );
        // Held at a part of the gun in the other hand: it goes with that.
        record(&mut session, true, true);
        bring(&mut session, right, Vec3::new(-0.2, 1.25, 0.2));
        let grip = place(&session, ids["Grip"]);
        bring(&mut session, left, grip + Vec3::new(0.05, 0.0, 0.0));
        record(&mut session, false, true);
        session.pin_bone(left, Some(ids["Grip"])).unwrap();
        let apart =
            |session: &ProjectSession| place(session, left).distance(place(session, ids["Grip"]));
        let kept = apart(&session);
        drag(&mut session, right, [0.05, 0.03, 0.02], 0.1);
        assert!(
            (apart(&session) - kept).abs() < 2e-3,
            "{} {kept}",
            apart(&session)
        );
        // In all of the clip.
        session.apply_pins().unwrap();
        for key in 0..=30 {
            at(&mut session, key as f32 / 30.0);
            let off = (apart(&session) - kept).abs();
            assert!(off < 2e-3, "{key}: {off}");
        }
        // Held at something in the scene: it does not move at all.
        session.pin_bone(left, None).unwrap();
        at(&mut session, 0.5);
        // Well within its reach, however the shoulder goes.
        bring(&mut session, left, Vec3::new(0.2, 1.2, 0.3));
        session.pin_bone(left, Some(100)).unwrap();
        let still = place(&session, left);
        session.apply_pins().unwrap();
        for key in [0, 9, 30] {
            at(&mut session, key as f32 / 30.0);
            let off = place(&session, left).distance(still);
            assert!(off < 2e-3, "{key}: {off}");
        }
        // Not at what hangs on itself, and only ends of limbs.
        assert!(session.pin_bone(right, Some(ids["Gun"])).is_err());
        assert!(session.pin_bone(ids["Gun"], Some(100)).is_err());
        assert!(session.pin_bone(left, Some(999)).is_err());
    }

    #[test]
    fn copies_and_new_clips_are_made() {
        let root = Temp::new("clip-copy");
        let (mut session, ids) = session(&root.0);
        session.open_animation(Some((1, None))).unwrap();
        assert_eq!(session.animation_context()["imported"], true);
        record(&mut session, true, true);
        let before = json_of(&session, 0);
        drag(&mut session, ids["Hand.L"], [0.0; 3], 0.4);
        // The copy lies beside the folder an import makes anew, and takes
        // the place of the clip under its name.
        let copy = session.save_animation_as(None, true).unwrap();
        assert_eq!(copy, "Man Idle.aanim");
        let clips = &session.project.animators.components[&1].clips;
        assert_eq!(clips[0], copy);
        assert_eq!(json_of(&session, 0), before, "the old one is as it was");
        assert_eq!(session.clip(&copy).unwrap().name, "Idle");
        let context = session.animation_context();
        assert_eq!(
            (&context["clip"], &context["imported"]),
            (&json!(copy), &json!(false))
        );
        assert!(session.unsaved_clips().is_empty());
        // Beside it, with a name of its own.
        let beside = session
            .save_animation_as(Some("Clips/Aim.aanim".into()), false)
            .unwrap();
        assert_eq!(session.clip(&beside).unwrap().name, "Aim");
        assert_eq!(session.project.animators.components[&1].clips.len(), 4);
        for bad in ["Clips/Aim.aanim", "../Aim.aanim", "Aim.txt"] {
            assert!(
                session.save_animation_as(Some(bad.into()), true).is_err(),
                "{bad}"
            );
        }
        // From nothing, on an object without an Animator.
        let new = session.new_animation(100, None, 2.0).unwrap();
        assert_eq!(new, "Animations/New clip.aanim");
        assert!(session.project.animators.components.contains_key(&100));
        assert!(session.new_animation(999, None, 2.0).is_err());
        assert!(session.new_animation(100, None, 0.0).is_err());
        session
            .open_animation(Some((1, Some(beside.clone()))))
            .unwrap();
        assert!(session
            .open_animation(Some((1, Some(new.clone()))))
            .is_err());
        // Given up, and that undone.
        record(&mut session, true, true);
        drag(&mut session, ids["Hand.L"], [0.0; 3], 0.4);
        let changed = session.clip(&beside).unwrap();
        session.revert_animation().unwrap();
        assert!(session.unsaved_clips().is_empty());
        session.undo().unwrap();
        assert_eq!(*session.clip(&beside).unwrap(), *changed);
        session.open_animation(None).unwrap();
        assert_eq!(session.animation_context()["open"], false);
        assert!(session.pose_node(2, Transform::default()).is_err());
    }

    /// The man with a face that has shapes, and a lamp in his hand.
    fn faced(root: &Path) -> (ProjectSession, u32, u32) {
        let (mut session, ids) = session(root);
        let shapes = json!({"version": 1, "shapes": [
            {"name": "Smile", "weight": 0.25, "vertices": [0], "positions": [[0.0, 0.5, 0.0]]}]});
        std::fs::write(root.join("Man/face.ashapes"), shapes.to_string()).unwrap();
        std::fs::write(
            root.join("Man/face.obj"),
            "v 0 0 0\nv 1 0 0\nv 0 1 0\nvt 0 0\nvn 0 0 1\nf 1/1/1 2/1/1 3/1/1\n",
        )
        .unwrap();
        std::fs::write(root.join("Man/white.ppm"), "P3\n1 1\n255\n255 255 255\n").unwrap();
        let manifest = json!({"mesh": "Man/face.obj", "texture": "Man/white.ppm",
            "tint": [1.0, 1.0, 1.0, 1.0], "shapes": "Man/face.ashapes"});
        std::fs::write(root.join("Man/face.json"), manifest.to_string()).unwrap();
        let mut project = session.project.clone();
        let mut nodes = project.scene.nodes.iter_mut();
        let face = ids["Magazine"];
        nodes.find(|node| node.id == face).unwrap().asset = Some("Man/face.json".into());
        project.empty_nodes.remove(&face);
        let manifest: axiom_assets::Manifest = serde_json::from_value(manifest).unwrap();
        let settings = axiom_assets::MaterialSettings::from_manifest(&manifest);
        project
            .visual
            .materials
            .insert("Man/face.json".into(), settings);
        let lamp = ids["Bolt"];
        let light = axiom_project::LightSettings::new(axiom_project::LightKind::Point);
        project.lights.components.insert(lamp, light);
        session.project = project;
        (session, face, lamp)
    }

    #[test]
    fn shapes_of_an_object_are_set() {
        let temp = Temp::new("shapes");
        let (mut session, face, lamp) = faced(&temp.0);
        assert!(
            session.mesh_components(face).2,
            "it has the renderer of skins"
        );
        let of = |session: &ProjectSession| {
            let context =
                crate::project_commands::mesh_component(session, face, "skinned_mesh_renderer");
            context.unwrap()["shapes"].clone()
        };
        let known = |weight: f32| json!([{"name": "Smile", "weight": weight, "own": 0.25}]);
        assert_eq!(of(&session), known(0.25));
        session.set_mesh_shape(face, "Smile", Some(0.5)).unwrap();
        assert_eq!(of(&session), known(0.5));
        for (id, name, weight) in [
            (face, "Frown", 0.5),
            (face, "Smile", 50.0),
            (lamp, "Smile", 0.5),
            (9999, "Smile", 0.5),
        ] {
            assert!(session.set_mesh_shape(id, name, Some(weight)).is_err());
        }
        // A game begins with it.
        let game = session.project.start_game(&temp.0).unwrap();
        let game = game.game();
        assert_eq!(game.shapes(face).unwrap()["Smile"], 0.5);
        assert_eq!(
            game.look(face)
                .unwrap()
                .shapes
                .as_ref()
                .unwrap()
                .known
                .len(),
            1
        );
        session.undo().unwrap();
        assert_eq!(of(&session), known(0.25));
        session.redo().unwrap();
        session.set_mesh_shape(face, "Smile", None).unwrap();
        assert!(session.project.meshes.shapes.is_empty());
    }

    #[test]
    fn a_clip_gets_keys_of_colours_lamps_and_shapes() {
        let temp = Temp::new("values");
        let (mut session, face, lamp) = faced(&temp.0);
        let path = "Man/anim-0.aanim".to_owned();
        let smile = ClipValue::Shape("Smile".into());
        assert!(session
            .set_animation_value(face, &smile, &[1.0], None)
            .is_err());
        session
            .open_animation(Some((1, Some(path.clone()))))
            .unwrap();
        at(&mut session, 0.5);
        session.select(Some(face)).unwrap();
        let can = |session: &ProjectSession| -> Vec<Value> {
            let context = session.animation_context();
            let can = context["can"].as_array().unwrap().iter();
            can.map(|own| own["property"].clone()).collect()
        };
        let all = [
            json!("active"),
            json!("color"),
            json!("emission"),
            json!({"shape": "Smile"}),
        ];
        assert_eq!(can(&session), all);
        session
            .set_animation_value(face, &smile, &[1.0], None)
            .unwrap();
        session
            .set_animation_value(face, &smile, &[0.0], Some(0.0))
            .unwrap();
        session
            .set_animation_value(lamp, &ClipValue::Light, &[8.0], None)
            .unwrap();
        session
            .set_animation_value(1, &ClipValue::Active, &[1.0], None)
            .unwrap();
        assert!(!can(&session).contains(&json!({"shape": "Smile"})));
        at(&mut session, 0.25);
        let shown = session.animation_values();
        assert_eq!(shown[&(face, smile.clone())][0], 0.5);
        assert_eq!(shown[&(lamp, ClipValue::Light)][0], 8.0);
        let context = session.animation_context();
        assert_eq!(context["values"][0]["value"], json!([0.5]));
        assert_eq!(context["values"][0]["name"], "Magazine");
        assert_eq!(context["values"][0]["keyed"], false);
        assert_eq!(context["values"][2]["id"], 1);
        // What is not there, and what does not fit.
        for (id, property, value) in [
            (lamp, &smile, vec![1.0]),
            (face, &ClipValue::Light, vec![1.0]),
            (face, &ClipValue::Alpha, vec![1.0]),
            (face, &ClipValue::Color, vec![1.0]),
            (face, &smile, vec![f32::NAN]),
        ] {
            let wrong = session.set_animation_value(id, property, &value, None);
            assert!(wrong.is_err(), "{property:?}");
        }
        assert!(session
            .remove_animation_value(face, &smile, None, false)
            .is_err());
        // All keys of the object at a time are copied, moved and deleted.
        session
            .edit_keys(KeyAction::Copy, &[(face, 0.5)], 0.25)
            .unwrap();
        let count = |session: &ProjectSession| {
            let clip = session.clip(&path).unwrap();
            let of = clip.values.iter().find(|own| own.property == smile);
            of.map_or(0, |own| own.times.len())
        };
        assert_eq!(count(&session), 3);
        session
            .edit_keys(KeyAction::Delete, &[(1, 0.75)], 0.0)
            .unwrap();
        assert_eq!(count(&session), 2);
        session.undo().unwrap();
        assert_eq!(count(&session), 3);
        session.save_clip(&path).unwrap();
        let saved = std::fs::read_to_string(temp.0.join(&path)).unwrap();
        assert!(
            saved.contains("{\"shape\":\"Smile\"}"),
            "saved with the clip"
        );
        session
            .remove_animation_value(face, &smile, None, true)
            .unwrap();
        assert_eq!(count(&session), 0);
    }
}
