//! Skeletal animation of imported models (Unity's Animator, simplified).
//!
//! A model is a subtree of the scene under one root object. Clips animate
//! its nodes by **path from that root** (`Armature/Hips/Spine`), so a prefab
//! can be placed any number of times and renamed ids never break bindings.
//! A clip holds separate translation, rotation (quaternion) and scale
//! channels with their own key times, as glTF does. A skin names its joints
//! by path too and carries the source inverse bind matrices and four
//! influences per vertex.
//!
//! [`Rig`] is the model's node tree with authored local transforms;
//! [`BoundClip`] resolves a clip against it once; [`Pose`] evaluates local
//! and root-relative matrices without allocating; [`Deformer`] (feature
//! `skin`) skins a mesh on the CPU from a pose.
#[cfg(feature = "skin")]
use axiom_assets::shapes::MeshShapes;
use axiom_core::{Error, Result};
use glam::{Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use crate::avatar::{Avatar, AvatarKind, AVATAR_FILE};
use crate::humanoid::Humanoid;

pub const MODEL_CLIP_VERSION: u32 = 1;
pub const MAX_CHANNELS: usize = 2048;
/// Keys across all channels of one clip.
pub const MAX_CLIP_KEYS: usize = 400_000;
pub const MAX_RIG_NODES: usize = 2048;
pub const MAX_SKIN_JOINTS: usize = 256;
const MAX_FILE: u64 = 32 * 1024 * 1024;

pub use crate::Interpolation;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Property {
    Translation,
    /// Quaternion x, y, z, w.
    Rotation,
    Scale,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Channel {
    /// Node path from the model root; "" is the root itself.
    pub path: String,
    pub property: Property,
    #[serde(default)]
    pub interpolation: Interpolation,
    /// Strictly increasing key times, seconds.
    pub times: Vec<f32>,
    /// One value per time: xyz (w ignored) or a quaternion xyzw.
    pub values: Vec<[f32; 4]>,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelClip {
    pub version: u32,
    pub name: String,
    pub duration: f32,
    /// Whether it repeats, unless it is played otherwise. None: as the
    /// Animator that plays it is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub looping: Option<bool>,
    /// What scripts are told while it plays, by time.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<ClipEvent>,
    #[serde(default)]
    pub channels: Vec<Channel>,
    /// What else of objects it changes: colours, lamps, shapes of a face.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<ValueChannel>,
    /// Rest pose of the model the clip was made for (parents first), used
    /// to retarget it onto other skeletons. Empty in hand-written clips.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skeleton: Vec<RestBone>,
    /// The avatar of the model it was made for: the file beside it.
    #[serde(skip)]
    pub avatar: Option<Arc<Avatar>>,
}

/// What a clip changes of an object besides its place.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Value {
    /// Whether the object is on: 1 or 0, from key to key without a way
    /// between.
    Active,
    /// The colour of its material, red to alpha.
    Color,
    /// How it glows: red, green, blue.
    Emission,
    /// The brightness of its Light.
    Light,
    /// How solid an element of the interface is, with all in it.
    Alpha,
    /// How much of a shape of its mesh there is: a smile, a blink.
    Shape(String),
}

impl Value {
    /// How many numbers of a key it has.
    pub fn count(&self) -> usize {
        match self {
            Self::Color => 4,
            Self::Emission => 3,
            _ => 1,
        }
    }
}

/// Keys of one value of an object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ValueChannel {
    /// As that of a [`Channel`]; empty: the object of the Animator itself.
    pub path: String,
    pub property: Value,
    #[serde(default)]
    pub interpolation: Interpolation,
    pub times: Vec<f32>,
    pub values: Vec<[f32; 4]>,
}

impl ValueChannel {
    pub fn at(&self, time: f32) -> [f32; 4] {
        let next = self.times.partition_point(|key| *key <= time);
        let Some(last) = next.checked_sub(1) else {
            return self.values[0];
        };
        let (Some(to), Some(until)) = (self.values.get(next), self.times.get(next)) else {
            return self.values[last];
        };
        let from = self.values[last];
        if self.interpolation == Interpolation::Step || self.property == Value::Active {
            return from;
        }
        let share = (time - self.times[last]) / (until - self.times[last]);
        std::array::from_fn(|i| from[i] + (to[i] - from[i]) * share)
    }
}

/// A moment of a clip scripts are told of: a step, a blow.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClipEvent {
    /// Seconds from the start.
    pub time: f32,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<EventValue>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum EventValue {
    Flag(bool),
    Number(f64),
    Text(String),
}

/// One node of a clip's source skeleton in its rest pose.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestBone {
    /// Path from the model root ("Armature/Hips").
    pub path: String,
    /// Index of the parent bone in the skeleton (earlier), none at the top.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<usize>,
    pub translation: [f32; 3],
    /// Quaternion x, y, z, w.
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
}

/// Whether the bones list parents first and stand in finite places.
pub(crate) fn check_skeleton(skeleton: &[RestBone]) -> Result<()> {
    for (index, bone) in skeleton.iter().enumerate() {
        if bone.parent.is_some_and(|parent| parent >= index)
            || bone.path.chars().count() > 1024
            || bone
                .translation
                .iter()
                .chain(&bone.rotation)
                .chain(&bone.scale)
                .any(|value| !value.is_finite() || value.abs() > 1e6)
            || Quat::from_array(bone.rotation).length_squared() < 1e-8
        {
            return Err(Error("invalid animation skeleton".into()));
        }
    }
    Ok(())
}

fn read_bounded(path: &Path) -> Result<Vec<u8>> {
    let file = std::fs::File::open(path).map_err(|error| Error(error.to_string()))?;
    let mut bytes = Vec::new();
    file.take(MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| Error(error.to_string()))?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(Error("animation file exceeds the size limit".into()));
    }
    Ok(bytes)
}

impl ModelClip {
    /// Bytes its keys take in memory.
    pub fn payload_bytes(&self) -> usize {
        let keys: usize = self
            .channels
            .iter()
            .map(|channel| channel.times.len())
            .sum();
        let values: usize = self.values.iter().map(|own| own.times.len()).sum();
        (keys + values) * (std::mem::size_of::<f32>() + std::mem::size_of::<[f32; 4]>())
    }

    pub fn validate(&self) -> Result<()> {
        if self.version != MODEL_CLIP_VERSION {
            return Err(Error("unsupported animation clip version".into()));
        }
        if self.name.trim().is_empty() || self.name.chars().count() > 128 {
            return Err(Error(
                "animation clip needs a name up to 128 characters".into(),
            ));
        }
        if !self.duration.is_finite() || !(0.0..=3600.0).contains(&self.duration) {
            return Err(Error("animation clip duration must be 0..3600 s".into()));
        }
        if self.channels.len() > MAX_CHANNELS {
            return Err(Error("animation clip has too many channels".into()));
        }
        if self.skeleton.len() > MAX_RIG_NODES {
            return Err(Error("animation skeleton has too many bones".into()));
        }
        check_skeleton(&self.skeleton)?;
        for event in &self.events {
            let named = !event.name.trim().is_empty() && event.name.chars().count() <= 128;
            if !named || !(0.0..=self.duration + 1e-3).contains(&event.time) {
                return Err(Error(format!(
                    "event {:?} at {} s: an event of a clip needs a name of up to 128 characters and a time within the {} s of the clip",
                    event.name, event.time, self.duration
                )));
            }
            if matches!(event.value, Some(EventValue::Number(value)) if !value.is_finite()) {
                return Err(Error("animation values must be finite".into()));
            }
        }
        for own in &self.values {
            let sound = !own.times.is_empty()
                && own.times.len() == own.values.len()
                && own.path.chars().count() <= 1024
                && own.times.windows(2).all(|pair| pair[0] < pair[1])
                && own
                    .times
                    .iter()
                    .all(|time| (0.0..=self.duration + 1e-3).contains(time))
                && own
                    .values
                    .iter()
                    .flatten()
                    .all(|value| value.is_finite() && value.abs() <= 1e6);
            if !sound {
                return Err(Error(format!(
                    "the keys of {:?} of {:?} need times that increase within the clip and finite values",
                    own.property, own.path
                )));
            }
        }
        let values = self.values.iter().map(|own| own.times.len());
        let mut keys = self.events.len() + values.sum::<usize>();
        for channel in &self.channels {
            if channel.path.chars().count() > 1024 {
                return Err(Error("animation channel path is too long".into()));
            }
            if channel.times.is_empty() || channel.times.len() != channel.values.len() {
                return Err(Error("animation channel needs one value per key".into()));
            }
            keys += channel.times.len();
            if keys > MAX_CLIP_KEYS {
                return Err(Error("animation clip has too many keys".into()));
            }
            if channel
                .times
                .iter()
                .any(|time| !time.is_finite() || *time < 0.0 || *time > self.duration + 1e-3)
                || channel.times.windows(2).any(|pair| pair[1] <= pair[0])
            {
                return Err(Error(
                    "animation key times must increase within the clip".into(),
                ));
            }
            if channel
                .values
                .iter()
                .flatten()
                .any(|value| !value.is_finite() || value.abs() > 1e6)
            {
                return Err(Error("animation values must be finite".into()));
            }
            if channel.property == Property::Rotation
                && channel
                    .values
                    .iter()
                    .any(|q| Quat::from_array(*q).length_squared() < 1e-8)
            {
                return Err(Error("animation rotation is not a quaternion".into()));
            }
        }
        Ok(())
    }

    pub fn from_json(bytes: &[u8]) -> Result<Self> {
        let mut clip: Self = serde_json::from_slice(bytes)
            .map_err(|error| Error(format!("invalid animation clip: {error}")))?;
        clip.validate()?;
        clip.events.sort_by(|a, b| a.time.total_cmp(&b.time));
        Ok(clip)
    }

    /// The avatar beside a clip, when there is one: [`Self::load`] reads it
    /// too.
    pub fn avatar_file(path: &Path) -> Option<std::path::PathBuf> {
        let file = path.parent()?.join(AVATAR_FILE);
        file.is_file().then_some(file)
    }

    /// A clip with the avatar of its model.
    pub fn load(path: &Path) -> Result<Self> {
        let mut clip = Self::from_json(&read_bounded(path)?)?;
        if let Some(file) = Self::avatar_file(path) {
            let told = |error: Error| Error(format!("{AVATAR_FILE}: {}", error.0));
            clip.avatar = Some(Arc::new(Avatar::load(&file).map_err(told)?));
        }
        Ok(clip)
    }

    pub fn to_json(&self) -> Result<Vec<u8>> {
        self.validate()?;
        serde_json::to_vec(self).map_err(|error| Error(error.to_string()))
    }
}

/// The value of a channel at `time` (clamped to its keys).
/// What a channel has at a time.
pub fn sample(channel: &Channel, time: f32) -> [f32; 4] {
    let times = &channel.times;
    let last = times.len() - 1;
    if time <= times[0] {
        return channel.values[0];
    }
    if time >= times[last] {
        return channel.values[last];
    }
    let next = times.partition_point(|key| *key <= time);
    let previous = next - 1;
    let (a, b) = (channel.values[previous], channel.values[next]);
    if channel.interpolation == Interpolation::Step {
        return a;
    }
    let t = (time - times[previous]) / (times[next] - times[previous]);
    match channel.property {
        Property::Rotation => Quat::from_array(a)
            .normalize()
            .slerp(Quat::from_array(b).normalize(), t)
            .to_array(),
        _ => std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t),
    }
}

/// Per-vertex joint influences: indices into [`ModelSkin::joints`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Influence {
    pub joints: [u16; 4],
    pub weights: [f32; 4],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelSkin {
    pub version: u32,
    /// Joint node paths from the model root.
    pub joints: Vec<String>,
    /// Column-major inverse bind matrices, one per joint.
    pub inverse_binds: Vec<[f32; 16]>,
    /// One per mesh vertex, in the mesh's vertex order.
    pub influences: Vec<Influence>,
}

impl ModelSkin {
    /// The joints some of the mesh really hangs on.
    pub fn weighted(&self) -> Vec<String> {
        let mut used = vec![false; self.joints.len()];
        for own in &self.influences {
            for (joint, weight) in own.joints.iter().zip(own.weights) {
                if let Some(used) = used.get_mut(usize::from(*joint)) {
                    *used |= weight > 0.01;
                }
            }
        }
        let joints = self.joints.iter().zip(used);
        joints
            .filter(|(_, used)| *used)
            .map(|(path, _)| path.clone())
            .collect()
    }

    pub fn validate(&self) -> Result<()> {
        if self.version != 1 {
            return Err(Error("unsupported skin version".into()));
        }
        if self.joints.is_empty()
            || self.joints.len() > MAX_SKIN_JOINTS
            || self.inverse_binds.len() != self.joints.len()
        {
            return Err(Error("skin needs 1..256 joints with inverse binds".into()));
        }
        if self
            .inverse_binds
            .iter()
            .any(|matrix| !Mat4::from_cols_array(matrix).is_finite())
        {
            return Err(Error("invalid inverse bind matrix".into()));
        }
        for influence in &self.influences {
            if influence
                .weights
                .iter()
                .any(|weight| !weight.is_finite() || *weight < 0.0)
                || influence
                    .joints
                    .iter()
                    .zip(&influence.weights)
                    .any(|(joint, weight)| {
                        *weight > 0.0 && usize::from(*joint) >= self.joints.len()
                    })
            {
                return Err(Error("invalid skin influence".into()));
            }
        }
        Ok(())
    }

    pub fn from_json(bytes: &[u8]) -> Result<Self> {
        let skin: Self = serde_json::from_slice(bytes)
            .map_err(|error| Error(format!("invalid skin: {error}")))?;
        skin.validate()?;
        Ok(skin)
    }

    pub fn load(path: &Path) -> Result<Self> {
        Self::from_json(&read_bounded(path)?)
    }
}

/// One node of a rig: authored local transform and parent (parents come
/// first). Node 0 is the model root; its own transform belongs to the scene.
#[derive(Debug, Clone, PartialEq)]
pub struct RigNode {
    pub name: String,
    pub parent: Option<usize>,
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rig {
    nodes: Vec<RigNode>,
}

impl Rig {
    pub fn new(nodes: Vec<RigNode>) -> Result<Self> {
        if nodes.is_empty() || nodes.len() > MAX_RIG_NODES {
            return Err(Error("a rig needs 1..2048 nodes".into()));
        }
        if nodes[0].parent.is_some()
            || nodes
                .iter()
                .enumerate()
                .skip(1)
                .any(|(index, node)| node.parent.is_none_or(|parent| parent >= index))
        {
            return Err(Error("rig nodes must list parents before children".into()));
        }
        Ok(Self { nodes })
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn nodes(&self) -> &[RigNode] {
        &self.nodes
    }

    /// The node at a path from the root ("" is the root). The first child
    /// with a matching name is taken at each step.
    pub fn find(&self, path: &str) -> Option<usize> {
        let mut current = 0;
        for part in path.split('/').filter(|part| !part.is_empty()) {
            current = (current + 1..self.nodes.len()).find(|&index| {
                self.nodes[index].parent == Some(current) && self.nodes[index].name == part
            })?;
        }
        Some(current)
    }

    /// [`Self::find`], else the node with the same bone name anywhere
    /// (closest to the root), ignoring case and namespaces such as
    /// `mixamorig:` — clips from another file of the same skeleton.
    pub fn find_loose(&self, path: &str) -> Option<usize> {
        if let Some(found) = self.find(path) {
            return Some(found);
        }
        let wanted = bone_key(path.rsplit('/').next().unwrap_or(path));
        if wanted.is_empty() {
            return None;
        }
        (1..self.nodes.len())
            .filter(|&index| bone_key(&self.nodes[index].name) == wanted)
            .min_by_key(|&index| self.depth(index))
    }

    fn depth(&self, mut index: usize) -> usize {
        let mut depth = 0;
        while let Some(parent) = self.nodes.get(index).and_then(|node| node.parent) {
            index = parent;
            depth += 1;
        }
        depth
    }

    /// The nodes under those of `names` (paths or bone names) and these
    /// themselves; no names: all. Also the names that are not there.
    pub fn mask<'a>(&self, names: &'a [String]) -> (Vec<bool>, Vec<&'a str>) {
        let mut mask = vec![names.is_empty(); self.nodes.len()];
        let mut unknown = Vec::new();
        for name in names {
            match self.find_loose(name) {
                Some(node) => mask[node] = true,
                None => unknown.push(name.as_str()),
            }
        }
        // Parents come before their children.
        for index in 1..self.nodes.len() {
            mask[index] |= self.nodes[index].parent.is_some_and(|parent| mask[parent]);
        }
        (mask, unknown)
    }

    /// Path of a node from the root.
    pub fn path(&self, mut index: usize) -> String {
        let mut parts = Vec::new();
        while let Some(parent) = self.nodes.get(index).and_then(|node| node.parent) {
            parts.push(self.nodes[index].name.as_str());
            index = parent;
        }
        parts.reverse();
        parts.join("/")
    }
}

/// A bone name without namespace, case or separators ("mixamorig:Left_Arm"
/// → "leftarm").
pub(crate) fn bone_key(name: &str) -> String {
    name.rsplit(':')
        .next()
        .unwrap_or(name)
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Retargeting of a clip made for another humanoid (Unity's Humanoid
/// animation type): bone rotations are carried over as world-space changes
/// from each skeleton's rest pose, after turning the target's rest limbs
/// to point where the source's do (T-pose vs A-pose), and the hips move by
/// the source's motion scaled to the target's hip height.
#[derive(Debug, Clone)]
struct Retarget {
    parents: Vec<Option<usize>>,
    rest: Vec<(Vec3, Quat, Vec3)>,
    /// Inverse rest world rotation of each source bone.
    rest_inverse: Vec<Quat>,
    /// Source bone driven by each channel (rotations, hips translation).
    channels: Vec<(usize, usize)>,
    /// Per rig node: source bone and the target's aligned rest rotation.
    pairs: Vec<Option<(usize, Quat)>>,
    /// Rig hips, source hips and hip height ratio (target / source).
    hips: Option<(usize, usize, f32)>,
    mapped: usize,
    /// With an avatar: what keeps the feet on the legs and on the floor.
    stance: Option<Stance>,
    /// What of the clip is not carried over: bones and what they do.
    dropped: Vec<(String, Property)>,
    /// Why the clip is not played as it is.
    reason: String,
}

/// What an avatar adds to a retargeting.
#[derive(Debug, Clone)]
struct Stance {
    /// Where the hips of the rig and of the source are in the rest pose.
    hips: [Vec3; 2],
    /// By rig node that takes part: how far it is from its parent in rest.
    offsets: Vec<Option<Vec3>>,
    legs: Vec<Leg>,
}

#[derive(Debug, Clone)]
struct Leg {
    upper: usize,
    lower: usize,
    foot: usize,
    /// The end of the shin, in its space.
    ankle: Vec3,
    /// The foot does not hang on the shin.
    apart: bool,
    /// Toes that do not hang on the foot, and where they are in its space.
    toes: Option<(usize, Vec3)>,
    source_foot: usize,
    /// Where the feet stand in rest, of the rig and of the source.
    rest: [Vec3; 2],
}

impl Leg {
    fn of(
        side: char,
        humanoids: [&Humanoid; 2],
        parents: &[Option<usize>],
        matrices: [&[Mat4]; 2],
    ) -> Option<Self> {
        let slot = |part: &str| format!("{side}.{part}");
        let of = |humanoid: &Humanoid, part: &str| humanoid.slots.get(&slot(part)).copied();
        let [target, source] = humanoids;
        let (upper, lower) = (of(target, "upper_leg")?, of(target, "lower_leg")?);
        let (foot, source_foot) = (of(target, "foot")?, of(source, "foot")?);
        let at = |matrices: &[Mat4], bone: usize| matrices[bone].w_axis.truncate();
        let inside = |bone: usize, of: usize| {
            matrices[0][of]
                .inverse()
                .transform_point3(at(matrices[0], bone))
        };
        let under = |bone: usize, of: usize| {
            std::iter::successors(Some(bone), |bone| parents[*bone]).any(|bone| bone == of)
        };
        let toes = of(target, "toes").filter(|toes| !under(*toes, foot));
        let ankle = inside(foot, lower);
        (under(lower, upper) && ankle.is_finite()).then(|| Self {
            upper,
            lower,
            foot,
            ankle,
            apart: !under(foot, lower),
            toes: toes.map(|toes| (toes, inside(toes, foot))),
            source_foot,
            rest: [at(matrices[0], foot), at(matrices[1], source_foot)],
        })
    }
}

/// Root-space rest matrices of a parents-first skeleton.
fn rest_matrices(parents: &[Option<usize>], rest: &[(Vec3, Quat, Vec3)]) -> Vec<Mat4> {
    let mut matrices: Vec<Mat4> = Vec::with_capacity(rest.len());
    for (index, (translation, rotation, scale)) in rest.iter().enumerate() {
        let local = Mat4::from_scale_rotation_translation(*scale, *rotation, *translation);
        let parent = parents[index].map_or(Mat4::IDENTITY, |parent| matrices[parent]);
        matrices.push(parent * local);
    }
    matrices
}

fn world_rotations(parents: &[Option<usize>], rotations: &[Quat]) -> Vec<Quat> {
    let mut world: Vec<Quat> = Vec::with_capacity(rotations.len());
    for (index, rotation) in rotations.iter().enumerate() {
        let parent = parents[index].map_or(Quat::IDENTITY, |parent| world[parent]);
        world.push((parent * *rotation).normalize());
    }
    world
}

impl Retarget {
    /// None when either skeleton is not a humanoid, or when both are the
    /// same skeleton (then the clip plays as is).
    fn new(clip: &ModelClip, rig: &Rig, avatar: Option<&Avatar>) -> Option<Self> {
        use crate::humanoid::{detect, detect_all, next_slot, Bones};
        // The avatar of the clip's model counts along with one of the rig.
        let own = avatar.and(clip.avatar.as_deref());
        let other = |avatar: &Avatar| avatar.kind != AvatarKind::Humanoid;
        if avatar.is_some_and(other) || own.is_some_and(other) {
            return None;
        }
        if clip.skeleton.is_empty() {
            return None;
        }
        let parents: Vec<Option<usize>> = clip.skeleton.iter().map(|bone| bone.parent).collect();
        let source_names: Vec<&str> = clip
            .skeleton
            .iter()
            .map(|bone| bone.path.rsplit('/').next().unwrap_or(&bone.path))
            .collect();
        let find = if avatar.is_some() { detect_all } else { detect };
        let source = match own {
            Some(own) => {
                let place = |path: &str| clip.skeleton.iter().position(|bone| bone.path == path);
                own.humanoid(&parents, place)?
            }
            None => find(&Bones {
                names: source_names.clone(),
                parents: parents.clone(),
            })?,
        };
        let rig_parents: Vec<Option<usize>> = rig.nodes.iter().map(|node| node.parent).collect();
        let target = match avatar {
            Some(avatar) => avatar.humanoid(&rig_parents, |path| rig.find_loose(path))?,
            None => detect(&Bones {
                names: rig.nodes.iter().map(|node| node.name.as_str()).collect(),
                parents: rig_parents.clone(),
            })?,
        };
        let rest: Vec<(Vec3, Quat, Vec3)> = clip
            .skeleton
            .iter()
            .map(|bone| {
                let bone = own.and_then(|own| own.rest(&bone.path)).unwrap_or(bone);
                (
                    Vec3::from(bone.translation),
                    Quat::from_array(bone.rotation).normalize(),
                    Vec3::from(bone.scale),
                )
            })
            .collect();
        let source_matrices = rest_matrices(&parents, &rest);
        let source_world = world_rotations(
            &parents,
            &rest
                .iter()
                .map(|(_, rotation, _)| *rotation)
                .collect::<Vec<_>>(),
        );
        // How the bones stand in rest: as the avatar says, else as in the
        // scene.
        let known: Vec<Option<&RestBone>> = match avatar {
            Some(avatar) => (0..rig.len())
                .map(|index| avatar.rest(&rig.path(index)))
                .collect(),
            None => vec![None; rig.len()],
        };
        let rig_rest: Vec<(Vec3, Quat, Vec3)> = rig
            .nodes
            .iter()
            .zip(&known)
            .map(|(node, known)| match known {
                Some(bone) => (
                    Vec3::from(bone.translation),
                    Quat::from_array(bone.rotation).normalize(),
                    node.scale,
                ),
                None => (node.translation, node.rotation, node.scale),
            })
            .collect();
        let mut rig_rest_root = rig_rest;
        rig_rest_root[0] = (Vec3::ZERO, Quat::IDENTITY, Vec3::ONE);
        // Bones scaled in the scene are the same skeleton still.
        let made: Vec<(Vec3, Quat, Vec3)> = rig_rest_root
            .iter()
            .zip(&known)
            .map(|(rest, known)| {
                let scale = known.map_or(rest.2, |bone| Vec3::from(bone.scale));
                (rest.0, rest.1, scale)
            })
            .collect();
        let made = rest_matrices(&rig_parents, &made);
        let target_matrices = rest_matrices(&rig_parents, &rig_rest_root);
        let target_world = world_rotations(
            &rig_parents,
            &rig_rest_root
                .iter()
                .map(|(_, rotation, _)| *rotation)
                .collect::<Vec<_>>(),
        );
        let position = |matrices: &[Mat4], bone: usize| matrices[bone].w_axis.truncate();
        let hips_height = |matrices: &[Mat4], humanoid: &crate::humanoid::Humanoid| {
            position(matrices, humanoid.slots["hips"]).y
        };
        // Pairs: named slots, then the spine chains proportionally.
        let mut pairs: Vec<(String, usize, usize)> = target
            .slots
            .iter()
            .filter_map(|(slot, &bone)| Some((slot.clone(), bone, *source.slots.get(slot)?)))
            .collect();
        let (nt, ns) = (target.spine.len(), source.spine.len());
        if nt > 0 && ns > 0 {
            for (index, &bone) in target.spine.iter().enumerate() {
                let at = if nt == 1 {
                    0
                } else {
                    (index * (ns - 1) + (nt - 1) / 2) / (nt - 1)
                };
                pairs.push((format!("spine{index}"), bone, source.spine[at]));
            }
        }
        // Same skeleton (same bone names and proportions): play as is.
        let length = |matrices: &[Mat4], humanoid: &crate::humanoid::Humanoid, slot: &str| {
            let next = next_slot(slot)?;
            Some(
                (position(matrices, *humanoid.slots.get(&next)?)
                    - position(matrices, *humanoid.slots.get(slot)?))
                .length(),
            )
        };
        let close = |a: f32, b: f32| (a - b).abs() <= 0.02 * a.abs().max(b.abs()).max(1e-4);
        let same_names = pairs.iter().all(|(_, target_bone, source_bone)| {
            bone_key(&rig.nodes[*target_bone].name) == bone_key(source_names[*source_bone])
        });
        let same_proportions = close(
            hips_height(&made, &target),
            hips_height(&source_matrices, &source),
        ) && ["L.upper_arm", "L.lower_arm", "L.upper_leg", "L.lower_leg"]
            .iter()
            .all(|slot| {
                match (
                    length(&made, &target, slot),
                    length(&source_matrices, &source, slot),
                ) {
                    (Some(a), Some(b)) => close(a, b),
                    _ => true,
                }
            });
        if same_names && same_proportions {
            return None;
        }
        let heights = [
            hips_height(&made, &target),
            hips_height(&source_matrices, &source),
        ];
        let reason = if same_names {
            format!(
                "was made for other proportions (the hips at {:.3}, here at {:.3})",
                heights[1], heights[0]
            )
        } else {
            "was made for another skeleton".to_owned()
        };
        // Each target bone's rest turned to point like the source's.
        let pair_of = |slot: &str| {
            pairs
                .iter()
                .find(|(name, _, _)| name == slot)
                .map(|(_, target_bone, source_bone)| (*target_bone, *source_bone))
        };
        let mut aligned: BTreeMap<usize, (usize, Quat)> = BTreeMap::new();
        let mut order: Vec<&(String, usize, usize)> = pairs.iter().collect();
        order.sort_by_key(|(_, bone, _)| *bone);
        for (slot, target_bone, source_bone) in order {
            let next = if let Some(index) = slot.strip_prefix("spine") {
                let index: usize = index.parse().unwrap_or(0);
                pair_of(&format!("spine{}", index + 1))
                    .or_else(|| pair_of("neck"))
                    .or_else(|| pair_of("head"))
            } else if slot == "hips" {
                pair_of("spine0")
            } else {
                next_slot(slot).and_then(|next| pair_of(&next))
            };
            let swing = next.and_then(|(target_next, source_next)| {
                let target_direction = (position(&target_matrices, target_next)
                    - position(&target_matrices, *target_bone))
                .try_normalize()?;
                let source_direction = (position(&source_matrices, source_next)
                    - position(&source_matrices, *source_bone))
                .try_normalize()?;
                Some(Quat::from_rotation_arc(target_direction, source_direction))
            });
            // A bone without a child to aim by turns like its parent.
            let swing = swing.unwrap_or_else(|| {
                rig_parents[*target_bone]
                    .and_then(|parent| aligned.get(&parent))
                    .map_or(Quat::IDENTITY, |(_, rotation)| {
                        *rotation * target_world[rig_parents[*target_bone].unwrap_or(0)].inverse()
                    })
            });
            aligned.insert(
                *target_bone,
                (
                    *source_bone,
                    (swing * target_world[*target_bone]).normalize(),
                ),
            );
        }
        let mut pair_list = vec![None; rig.nodes.len()];
        for (&target_bone, &pair) in &aligned {
            pair_list[target_bone] = Some(pair);
        }
        let source_hips = source.slots["hips"];
        let target_hips = target.slots["hips"];
        let source_height = hips_height(&source_matrices, &source);
        let ratio = if source_height.abs() > 1e-4 {
            hips_height(&target_matrices, &target) / source_height
        } else {
            1.0
        };
        let index_of: BTreeMap<&str, usize> = clip
            .skeleton
            .iter()
            .enumerate()
            .map(|(index, bone)| (bone.path.as_str(), index))
            .collect();
        let channels = clip
            .channels
            .iter()
            .enumerate()
            .filter_map(|(channel, data)| {
                let bone = *index_of.get(data.path.as_str())?;
                let used = avatar.is_some()
                    || data.property == Property::Rotation
                    || (data.property == Property::Translation && bone == source_hips);
                used.then_some((bone, channel))
            })
            .collect();
        let position = |matrices: &[Mat4], bone: usize| matrices[bone].w_axis.truncate();
        let stance = avatar.map(|_| Stance {
            hips: [
                position(&target_matrices, target_hips),
                position(&source_matrices, source_hips),
            ],
            offsets: rig_rest_root
                .iter()
                .zip(&pair_list)
                .map(|(rest, pair)| pair.map(|_| rest.0))
                .collect(),
            legs: ['L', 'R']
                .into_iter()
                .filter_map(|side| {
                    let matrices = [&target_matrices[..], &source_matrices[..]];
                    Leg::of(side, [&target, &source], &rig_parents, matrices)
                })
                .collect(),
        });
        // What the clip moves and nothing here follows.
        let mut follows = vec![false; parents.len()];
        for (source, _) in pair_list.iter().flatten() {
            follows[*source] = true;
        }
        for bone in (0..parents.len()).rev() {
            if let Some(parent) = parents[bone].filter(|_| follows[bone]) {
                follows[parent] = true;
            }
        }
        let above_hips: Vec<usize> =
            std::iter::successors(Some(source_hips), |bone| parents[*bone]).collect();
        let feet: Vec<usize> = stance
            .iter()
            .flat_map(|stance| stance.legs.iter().map(|leg| leg.source_foot))
            .collect();
        let mut dropped = Vec::new();
        for channel in &clip.channels {
            let Some(&bone) = index_of.get(channel.path.as_str()) else {
                continue;
            };
            let shifts = match avatar {
                Some(_) => above_hips.contains(&bone) || feet.contains(&bone),
                None => bone == source_hips,
            };
            let (translation, rotation, scale) = rest[bone];
            let far = |from: Vec3, most: f32| {
                let value = |value: &[f32; 4]| Vec3::new(value[0], value[1], value[2]);
                let mut values = channel.values.iter();
                values.any(|key| value(key).distance(from) > most)
            };
            let world = source_matrices[bone].x_axis.truncate().length().max(1e-6);
            let grown = world / rest[bone].2.x.abs().max(1e-6);
            let (carried, moves) = match channel.property {
                Property::Translation => (
                    shifts,
                    far(translation, 0.01 * heights[1].abs().max(1e-3) / grown),
                ),
                Property::Rotation => {
                    let mut values = channel.values.iter();
                    let turned = values
                        .any(|key| Quat::from_array(*key).normalize().dot(rotation).abs() < 0.9998);
                    (follows[bone], turned)
                }
                Property::Scale => (false, far(scale, 0.02)),
            };
            if moves && !carried {
                dropped.push((source_names[bone].to_owned(), channel.property));
            }
        }
        Some(Self {
            stance,
            dropped,
            reason,
            rest_inverse: source_world
                .iter()
                .map(|rotation| rotation.inverse())
                .collect(),
            parents,
            rest,
            channels,
            mapped: aligned.len(),
            pairs: pair_list,
            hips: ratio
                .is_finite()
                .then_some((target_hips, source_hips, ratio.clamp(0.01, 100.0))),
        })
    }
}

/// A clip resolved against a rig: (rig node, channel) pairs, or a
/// humanoid retargeting when the clip was made for another skeleton.
#[derive(Debug, Clone)]
pub struct BoundClip {
    clip: Arc<ModelClip>,
    bindings: Vec<(usize, usize)>,
    missing: usize,
    retarget: Option<Retarget>,
    /// By rig node.
    drives: Vec<bool>,
}

/// The events on one piece of the way of a [`Clock`], in the order they come.
pub fn events_on(
    events: &[ClipEvent],
    [from, to]: [f32; 2],
    begins: bool,
) -> impl Iterator<Item = usize> + '_ {
    let back = to < from;
    let count = events.len();
    let order = (0..count).map(move |at| if back { count - 1 - at } else { at });
    order.filter(move |at| {
        let time = events[*at].time;
        let passed = if back {
            time < from && time >= to
        } else {
            time > from && time <= to
        };
        passed || begins && time == from
    })
}

impl BoundClip {
    pub fn bind(clip: impl Into<Arc<ModelClip>>, rig: &Rig) -> Result<Self> {
        let clip = clip.into();
        clip.validate()?;
        Ok(Self::bind_valid(clip, rig))
    }

    /// [`Self::bind`] for a clip that is known to be valid, as
    /// [`ModelClip::load`] gives it.
    pub fn bind_valid(clip: Arc<ModelClip>, rig: &Rig) -> Self {
        Self::bind_avatar(clip, rig, None)
    }

    /// [`Self::bind_valid`] on the bones of a model with an avatar.
    pub fn bind_avatar(clip: Arc<ModelClip>, rig: &Rig, avatar: Option<&Avatar>) -> Self {
        let mut bindings = Vec::with_capacity(clip.channels.len());
        let mut missing = 0;
        for (index, channel) in clip.channels.iter().enumerate() {
            match rig.find_loose(&channel.path) {
                Some(node) => bindings.push((node, index)),
                None => missing += 1,
            }
        }
        let retarget = Retarget::new(&clip, rig, avatar);
        if retarget.is_some() {
            missing = 0;
        }
        let mut drives = vec![false; rig.len()];
        match &retarget {
            Some(retarget) => {
                for (out, pair) in drives.iter_mut().zip(&retarget.pairs) {
                    *out = pair.is_some();
                }
                if let Some((hips, ..)) = retarget.hips {
                    drives[hips] = true;
                }
            }
            None => bindings.iter().for_each(|(node, _)| drives[*node] = true),
        }
        // The root's own transform is the scene's.
        drives[0] = false;
        Self {
            clip,
            bindings,
            missing,
            retarget,
            drives,
        }
    }

    /// Which nodes the clip moves to other places, not only turns.
    pub fn places(&self) -> Vec<bool> {
        let mut places = vec![false; self.drives.len()];
        if let Some(retarget) = &self.retarget {
            retarget.hips.iter().for_each(|hips| places[hips.0] = true);
            return places;
        }
        for (node, channel) in &self.bindings {
            places[*node] |= self.clip.channels[*channel].property == Property::Translation;
        }
        places
    }

    /// Whether the clip moves each node of the rig.
    pub fn drives(&self) -> &[bool] {
        &self.drives
    }

    /// Whether the clip is retargeted from another humanoid skeleton.
    pub fn retargeted(&self) -> bool {
        self.retarget.is_some()
    }

    /// Why the clip is retargeted, and what it moves that is not carried
    /// over by that: bones with what they do.
    pub fn dropped(&self) -> Option<(&str, &[(String, Property)])> {
        let retarget = self.retarget.as_ref()?;
        (!retarget.dropped.is_empty()).then_some((&retarget.reason, &retarget.dropped[..]))
    }

    /// Rig bones a retargeted clip drives.
    pub fn mapped(&self) -> usize {
        self.retarget.as_ref().map_or(0, |retarget| retarget.mapped)
    }

    /// The path a node of the rig has in the clip, when it is moved by it as
    /// it is.
    pub fn path_of(&self, node: usize) -> Option<&str> {
        let mut bindings = self.bindings.iter();
        let (_, channel) = bindings.find(|(own, _)| *own == node)?;
        Some(&self.clip.channels[*channel].path)
    }

    pub fn clip(&self) -> &Arc<ModelClip> {
        &self.clip
    }

    pub fn name(&self) -> &str {
        &self.clip.name
    }

    pub fn duration(&self) -> f32 {
        self.clip.duration
    }

    /// Channels whose node is not in the rig (renamed or deleted).
    pub fn missing(&self) -> usize {
        self.missing
    }
}

/// Local transforms and root-relative matrices of a rig.
#[derive(Default, Debug, Clone)]
pub struct Pose {
    translation: Vec<Vec3>,
    rotation: Vec<Quat>,
    scale: Vec<Vec3>,
    matrices: Vec<Mat4>,
    /// Retargeting scratch: source locals and worlds, rig world rotations.
    source_local: Vec<(Vec3, Quat, Vec3)>,
    source_world: Vec<Quat>,
    source_matrices: Vec<Mat4>,
    world: Vec<Quat>,
}

impl Pose {
    pub fn new(rig: &Rig) -> Self {
        let mut pose = Self {
            translation: vec![Vec3::ZERO; rig.len()],
            rotation: vec![Quat::IDENTITY; rig.len()],
            scale: vec![Vec3::ONE; rig.len()],
            matrices: vec![Mat4::IDENTITY; rig.len()],
            source_local: Vec::new(),
            source_world: Vec::new(),
            source_matrices: Vec::new(),
            world: vec![Quat::IDENTITY; rig.len()],
        };
        pose.evaluate(rig, None, 0.0);
        pose
    }

    /// The rig's authored pose, then the clip sampled at `time`.
    pub fn evaluate(&mut self, rig: &Rig, clip: Option<&BoundClip>, time: f32) {
        for (index, node) in rig.nodes.iter().enumerate() {
            self.translation[index] = node.translation;
            self.rotation[index] = node.rotation;
            self.scale[index] = node.scale;
        }
        if let Some((clip, retarget)) = clip.and_then(|clip| Some((clip, clip.retarget.as_ref()?)))
        {
            self.retarget(rig, clip, retarget, time);
            return;
        }
        if let Some(clip) = clip {
            for &(node, channel) in &clip.bindings {
                let channel = &clip.clip.channels[channel];
                let value = sample(channel, time);
                match channel.property {
                    Property::Translation => {
                        self.translation[node] = Vec3::new(value[0], value[1], value[2])
                    }
                    Property::Rotation => self.rotation[node] = Quat::from_array(value).normalize(),
                    Property::Scale => self.scale[node] = Vec3::new(value[0], value[1], value[2]),
                }
            }
        }
        self.place(rig);
    }

    /// Root-relative matrices of the local transforms.
    pub(crate) fn place(&mut self, rig: &Rig) {
        // The root's own transform is the scene's; the rig is root-relative.
        self.matrices[0] = Mat4::IDENTITY;
        for (index, node) in rig.nodes.iter().enumerate().skip(1) {
            let local = Mat4::from_scale_rotation_translation(
                self.scale[index],
                self.rotation[index],
                self.translation[index],
            );
            let parent = self.matrices[node.parent.unwrap_or(0)];
            self.matrices[index] = parent * local;
        }
    }

    /// Another local rotation of a node; [`Self::place`] works out where that
    /// puts everything.
    pub(crate) fn turn(&mut self, node: usize, turn: Quat) {
        if turn.is_finite() {
            self.rotation[node] = turn.normalize();
        }
    }

    /// Put a node at a matrix from the root of the rig; what is under it
    /// comes along.
    pub(crate) fn put(&mut self, rig: &Rig, node: usize, matrix: Mat4) {
        let parent = self.matrices[rig.nodes[node].parent.unwrap_or(0)];
        let local = parent.inverse() * matrix;
        if !local.is_finite() {
            return;
        }
        let (_, rotation, translation) = local.to_scale_rotation_translation();
        (self.rotation[node], self.translation[node]) = (rotation, translation);
        self.place(rig);
    }

    /// Take the transforms of another pose of the same rig.
    pub fn copy_from(&mut self, other: &Self) {
        self.translation.clone_from(&other.translation);
        self.rotation.clone_from(&other.rotation);
        self.scale.clone_from(&other.scale);
        self.matrices.clone_from(&other.matrices);
    }

    /// Mix in another pose of the same rig: 0 leaves this one, 1 is `other`.
    pub fn blend(&mut self, rig: &Rig, other: &Self, amount: f32) {
        let amount = amount.clamp(0.0, 1.0);
        for index in 0..rig.len() {
            self.translation[index] =
                self.translation[index].lerp(other.translation[index], amount);
            self.rotation[index] = self.rotation[index]
                .slerp(other.rotation[index], amount)
                .normalize();
            self.scale[index] = self.scale[index].lerp(other.scale[index], amount);
        }
        self.place(rig);
    }

    /// Mix another pose in on the nodes of `mask` only; the rest keeps its
    /// place under its parents.
    pub fn overlay(&mut self, rig: &Rig, other: &Self, mask: &[bool], amount: f32) {
        for index in (0..rig.len()).filter(|index| mask[*index]) {
            self.translation[index] =
                self.translation[index].lerp(other.translation[index], amount);
            self.rotation[index] = self.rotation[index]
                .slerp(other.rotation[index], amount)
                .normalize();
            self.scale[index] = self.scale[index].lerp(other.scale[index], amount);
        }
        self.place(rig);
    }

    /// Add what `other` has more than `begin` on the nodes of `mask`.
    pub fn add(&mut self, rig: &Rig, other: &Self, begin: &Self, mask: &[bool], amount: f32) {
        for index in (0..rig.len()).filter(|index| mask[*index]) {
            let moved = other.translation[index] - begin.translation[index];
            self.translation[index] += moved * amount;
            let turned = begin.rotation[index].inverse() * other.rotation[index];
            let turned = Quat::IDENTITY.slerp(turned.normalize(), amount);
            self.rotation[index] = (self.rotation[index] * turned).normalize();
            let from = begin.scale[index];
            let grown = Vec3::select(
                from.abs().cmpgt(Vec3::splat(1e-6)),
                other.scale[index] / from,
                Vec3::ONE,
            );
            self.scale[index] *= Vec3::ONE.lerp(grown, amount);
        }
        self.place(rig);
    }

    fn retarget(&mut self, rig: &Rig, clip: &BoundClip, retarget: &Retarget, time: f32) {
        // The source skeleton at `time`.
        self.source_local.clear();
        self.source_local.extend_from_slice(&retarget.rest);
        for &(bone, channel) in &retarget.channels {
            let channel = &clip.clip.channels[channel];
            let value = sample(channel, time);
            match channel.property {
                Property::Rotation => {
                    self.source_local[bone].1 = Quat::from_array(value).normalize()
                }
                Property::Translation => {
                    self.source_local[bone].0 = Vec3::new(value[0], value[1], value[2])
                }
                Property::Scale => {
                    self.source_local[bone].2 = Vec3::new(value[0], value[1], value[2])
                }
            }
        }
        self.source_world.clear();
        self.source_matrices.clear();
        for (index, &(translation, rotation, scale)) in self.source_local.iter().enumerate() {
            let parent = retarget.parents[index];
            let world = parent.map_or(Quat::IDENTITY, |parent| self.source_world[parent]);
            self.source_world.push((world * rotation).normalize());
            let matrix = parent.map_or(Mat4::IDENTITY, |parent| self.source_matrices[parent]);
            self.source_matrices
                .push(matrix * Mat4::from_scale_rotation_translation(scale, rotation, translation));
        }
        // The rig: mapped bones take the source's world-space change.
        self.world.resize(rig.len(), Quat::IDENTITY);
        self.world[0] = Quat::IDENTITY;
        self.matrices[0] = Mat4::IDENTITY;
        for (index, node) in rig.nodes.iter().enumerate().skip(1) {
            let parent = node.parent.unwrap_or(0);
            let stance = retarget.stance.as_ref();
            if let Some(offset) = stance.and_then(|stance| stance.offsets[index]) {
                self.translation[index] = offset;
            }
            if let Some((source, aligned)) = retarget.pairs[index] {
                let world = (self.source_world[source] * retarget.rest_inverse[source] * aligned)
                    .normalize();
                self.rotation[index] = (self.world[parent].inverse() * world).normalize();
                self.world[index] = world;
            } else {
                self.world[index] = (self.world[parent] * self.rotation[index]).normalize();
            }
            if let Some((hips, source, ratio)) = retarget.hips {
                if hips == index {
                    let now = self.source_matrices[source].w_axis.truncate();
                    let target = match &retarget.stance {
                        Some(stance) => stance.hips[0] + (now - stance.hips[1]) * ratio,
                        None => now * ratio,
                    };
                    let local = self.matrices[parent].inverse().transform_point3(target);
                    if local.is_finite() {
                        self.translation[index] = local;
                    }
                }
            }
            let local = Mat4::from_scale_rotation_translation(
                self.scale[index],
                self.rotation[index],
                self.translation[index],
            );
            self.matrices[index] = self.matrices[parent] * local;
        }
        if let Some(stance) = &retarget.stance {
            let ratio = retarget.hips.map_or(1.0, |(.., ratio)| ratio);
            self.stand(rig, stance, ratio);
        }
    }

    /// Bend the legs so that the feet are where the source has them, as high
    /// above the floor for its size, and put loose feet on the legs.
    fn stand(&mut self, rig: &Rig, stance: &Stance, ratio: f32) {
        let mut loose = Vec::new();
        for leg in &stance.legs {
            let at = |matrices: &[Mat4], bone: usize| matrices[bone].w_axis.truncate();
            let hip = at(&self.matrices, leg.upper);
            let knee = at(&self.matrices, leg.lower);
            let ankle = self.matrices[leg.lower].transform_point3(leg.ankle);
            let moved = at(&self.source_matrices, leg.source_foot) - leg.rest[1];
            let goal = leg.rest[0] + moved * ratio;
            let Some([first, second]) = crate::edit::bend([hip, knee, ankle], goal, Vec3::ZERO)
            else {
                continue;
            };
            // Turn the thigh, the shin, and the foot back to where it looks.
            let parent = |bone: usize| self.world[rig.nodes[bone].parent.unwrap_or(0)];
            let upper = parent(leg.upper).inverse() * first * self.world[leg.upper];
            let lower = (first * parent(leg.lower)).inverse() * second * self.world[leg.lower];
            if !leg.apart {
                let foot = (second * parent(leg.foot)).inverse() * self.world[leg.foot];
                self.rotation[leg.foot] = foot.normalize();
            }
            self.rotation[leg.upper] = upper.normalize();
            self.rotation[leg.lower] = lower.normalize();
            if leg.apart {
                loose.push((leg.foot, leg.lower, leg.ankle));
            }
            if let Some((toes, from)) = leg.toes {
                loose.push((toes, leg.foot, from));
            }
        }
        self.place(rig);
        for (bone, of, from) in loose {
            let place = self.matrices[of].transform_point3(from);
            let parent = self.matrices[rig.nodes[bone].parent.unwrap_or(0)];
            let local = parent.inverse().transform_point3(place);
            if local.is_finite() {
                self.translation[bone] = local;
                self.place(rig);
            }
        }
    }

    /// Local matrix of a rig node (relative to its parent).
    pub fn local(&self, index: usize) -> Option<Mat4> {
        Some(Mat4::from_scale_rotation_translation(
            *self.scale.get(index)?,
            *self.rotation.get(index)?,
            *self.translation.get(index)?,
        ))
    }

    /// Root-relative matrix of a rig node.
    pub fn matrix(&self, index: usize) -> Option<Mat4> {
        self.matrices.get(index).copied()
    }

    pub fn matrices(&self) -> &[Mat4] {
        &self.matrices
    }
}

/// Playback clock of a clip: time, speed and looping.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Clock {
    pub time: f32,
    pub speed: f32,
    pub looping: bool,
    pub playing: bool,
    /// How a clip ends besides `looping` (Unity's wrap modes).
    pub wrap: Wrap,
}

/// What happens at a clip's end (Unity's Animation wrap modes).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wrap {
    /// `looping` decides: repeat, or stop at the end.
    #[default]
    Default,
    /// Stop and go back to the first frame.
    Once,
    Loop,
    /// Forwards, backwards, forwards…
    PingPong,
    /// Hold the last frame (still playing).
    ClampForever,
}

/// Passes of a clip within one tick that are told one by one.
const MOST_PASSES: usize = 64;

impl Clock {
    pub fn advance(&mut self, seconds: f32, duration: f32) {
        self.advance_by(seconds, duration, |_, _| ());
    }

    /// [`Self::advance`], telling what way it goes: from one time to another,
    /// in pieces where it turns around or begins anew. The first number is
    /// where a piece begins; it is part of the piece only when the second
    /// says so (a new pass), its end always is.
    pub fn advance_by(&mut self, seconds: f32, duration: f32, mut way: impl FnMut([f32; 2], bool)) {
        if !self.playing || !seconds.is_finite() {
            return;
        }
        let from = self.time;
        self.time += seconds * self.speed;
        if duration <= 0.0 {
            self.time = 0.0;
            return;
        }
        let repeat = |clock: &mut Self, way: &mut dyn FnMut([f32; 2], bool)| {
            let far = clock.time;
            clock.time = far.rem_euclid(duration);
            // How often it began anew.
            let passes = ((far - clock.time) / duration).round();
            let (start, end) = if passes < 0.0 {
                (duration, 0.0)
            } else {
                (0.0, duration)
            };
            if passes == 0.0 {
                way([from, clock.time], false);
                return;
            }
            way([from, end], false);
            // A clip of next to nothing passes thousands of times in a
            // tick; so often nobody has to hear of it.
            for _ in 1..(passes.abs() as usize).min(MOST_PASSES) {
                way([start, end], true);
            }
            way([start, clock.time], true);
        };
        match self.wrap {
            Wrap::Default => {}
            Wrap::Loop => return repeat(self, &mut way),
            Wrap::Once => {
                way([from, self.time.clamp(0.0, duration)], false);
                if self.time >= duration || self.time < 0.0 {
                    self.time = 0.0;
                    self.playing = false;
                }
                return;
            }
            Wrap::PingPong => {
                // Bounce between the ends: reverse at each.
                self.time = self.time.clamp(-duration * 1e3, duration * 1e3);
                let mut begin = from;
                for _ in 0..2048 {
                    if self.time > duration {
                        way([begin, duration], false);
                        begin = duration;
                        self.time = duration * 2.0 - self.time;
                        self.speed = -self.speed.abs();
                    } else if self.time < 0.0 {
                        way([begin, 0.0], false);
                        begin = 0.0;
                        self.time = -self.time;
                        self.speed = self.speed.abs();
                    } else {
                        break;
                    }
                }
                self.time = self.time.clamp(0.0, duration);
                way([begin, self.time], false);
                return;
            }
            Wrap::ClampForever => {
                self.time = self.time.clamp(0.0, duration);
                way([from, self.time], false);
                return;
            }
        }
        if self.looping {
            repeat(self, &mut way);
        } else {
            let over = self.time >= duration || self.time <= 0.0;
            self.time = self.time.clamp(0.0, duration);
            way([from, self.time], false);
            if over {
                self.playing = false;
            }
        }
    }
}

/// CPU linear-blend skinning of one mesh from joint world matrices.
///
/// Skin matrix = inverse(mesh world) · joint world · inverse bind, so the
/// output stays in the mesh node's space and the host draws it with that
/// node's world matrix. World matrices come from whatever drives the scene
/// (the editor's authored pose, an animator, a running game).
#[cfg(feature = "skin")]
#[derive(Clone)]
pub struct Deformer {
    rest: Arc<Rest>,
    /// The influences used when they are not all (see
    /// [`Deformer::set_max_influences`]).
    limited: Option<Vec<Influence>>,
    /// Empty until the first [`Deformer::deform`].
    vertices: Vec<axiom_assets::Vertex>,
    /// Those of one character share them.
    matrices: Arc<Vec<Mat4>>,
    normals: Vec<Mat4>,
    max_influences: usize,
    /// `vertices` are the pose in `matrices`.
    posed: bool,
    /// The shapes it has now: which, and how much.
    mixes: Vec<(u32, f32)>,
}

/// The unposed mesh and how it hangs on its bones: one for all objects that
/// show it.
#[cfg(feature = "skin")]
struct Rest {
    /// Another number for each there ever was.
    id: u64,
    inverse_binds: Vec<Mat4>,
    /// Normalized influences as imported.
    influences: Vec<Influence>,
    bind: Bind,
    bounds: (Vec3, Vec3),
    /// What it was made from.
    skin: Option<Arc<ModelSkin>>,
    shapes: Option<Arc<MeshShapes>>,
}

#[cfg(feature = "skin")]
enum Bind {
    Own(Vec<axiom_assets::Vertex>),
    Asset(Arc<axiom_assets::Asset>),
}

/// The matrices of joints from an unposed mesh to the posed one, into
/// `matrices`; false when one of them is invalid.
#[cfg(feature = "skin")]
pub fn place_joints(
    inverse_binds: &[Mat4],
    mesh_world: Mat4,
    joint_worlds: &[Mat4],
    matrices: &mut Vec<Mat4>,
) -> bool {
    matrices.clear();
    let to_mesh = mesh_world.inverse();
    if joint_worlds.len() != inverse_binds.len() || !to_mesh.is_finite() {
        return false;
    }
    let joints = joint_worlds.iter().zip(inverse_binds);
    matrices.extend(joints.map(|(world, bind)| to_mesh * *world * *bind));
    let far = |matrix: &Mat4| matrix.w_axis.truncate().abs().max_element() > 1e6;
    !matrices.iter().any(|m| !m.is_finite() || far(m))
}

#[cfg(feature = "skin")]
impl Rest {
    fn new(skin: &ModelSkin, bind: Bind) -> Result<Self> {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let mut rest = Self {
            id: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            inverse_binds: Vec::new(),
            influences: Vec::new(),
            bind,
            bounds: (Vec3::ZERO, Vec3::ZERO),
            skin: None,
            shapes: None,
        };
        skin.validate()?;
        let count = rest.vertices().len();
        if skin.influences.len() != count {
            return Err(Error(format!(
                "skin has {} influences for {count} vertices",
                skin.influences.len(),
            )));
        }
        let mut influences = skin.influences.clone();
        for influence in &mut influences {
            let total: f32 = influence.weights.iter().sum();
            if total > 1e-6 {
                for weight in &mut influence.weights {
                    *weight /= total;
                }
            } else {
                // Unweighted vertices follow the first joint.
                influence.weights = [1.0, 0.0, 0.0, 0.0];
                influence.joints = [0; 4];
            }
        }
        rest.influences = influences;
        rest.inverse_binds = skin
            .inverse_binds
            .iter()
            .map(Mat4::from_cols_array)
            .collect();
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for vertex in rest.vertices() {
            let position = Vec3::from_array(vertex.position);
            min = min.min(position);
            max = max.max(position);
        }
        if min.is_finite() && max.is_finite() {
            rest.bounds = (min, max);
        }
        Ok(rest)
    }

    fn vertices(&self) -> &[axiom_assets::Vertex] {
        match &self.bind {
            Bind::Own(vertices) => vertices,
            Bind::Asset(asset) => &asset.mesh.vertices,
        }
    }
}

#[cfg(feature = "skin")]
impl Deformer {
    pub fn new(skin: &ModelSkin, bind: &[axiom_assets::Vertex]) -> Result<Self> {
        Rest::new(skin, Bind::Own(bind.to_vec())).map(|rest| Self::of(Arc::new(rest)))
    }

    /// The mesh of an asset: all that show it share what does not move.
    pub fn shared(skin: &Arc<ModelSkin>, asset: &Arc<axiom_assets::Asset>) -> Result<Self> {
        Self::shaped_by(Some(skin), None, asset)
    }

    /// [`Self::shared`] with the shapes of the mesh. Without a skin all of it
    /// follows one joint: the object that shows it.
    pub fn shaped_by(
        skin: Option<&Arc<ModelSkin>>,
        shapes: Option<&Arc<MeshShapes>>,
        asset: &Arc<axiom_assets::Asset>,
    ) -> Result<Self> {
        type Known = Vec<std::sync::Weak<Rest>>;
        static KNOWN: std::sync::Mutex<Known> = std::sync::Mutex::new(Vec::new());
        let known = || {
            KNOWN
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };
        fn one<T>(own: &Option<Arc<T>>, other: Option<&Arc<T>>) -> bool {
            own.as_ref().map(Arc::as_ptr) == other.map(Arc::as_ptr)
        }
        let same = |rest: &Arc<Rest>| {
            matches!(&rest.bind, Bind::Asset(own) if Arc::ptr_eq(own, asset))
                && one(&rest.skin, skin)
                && one(&rest.shapes, shapes)
        };
        let found = known()
            .iter()
            .filter_map(std::sync::Weak::upgrade)
            .find(same);
        if let Some(rest) = found {
            return Ok(Self::of(rest));
        }
        let count = asset.mesh.vertices.len();
        if let Some(shapes) = shapes {
            shapes.validate(count)?;
        }
        let bind = Bind::Asset(asset.clone());
        let mut rest = match skin {
            Some(skin) => Rest::new(skin, bind)?,
            None => {
                let whole = Influence {
                    joints: [0; 4],
                    weights: [1.0, 0.0, 0.0, 0.0],
                };
                let skin = ModelSkin {
                    version: 1,
                    joints: vec![String::new()],
                    inverse_binds: vec![Mat4::IDENTITY.to_cols_array()],
                    influences: vec![whole; count],
                };
                Rest::new(&skin, bind)?
            }
        };
        rest.skin = skin.cloned();
        rest.shapes = shapes.cloned();
        let rest = Arc::new(rest);
        let mut known = known();
        known.retain(|rest| rest.strong_count() > 0);
        known.push(Arc::downgrade(&rest));
        Ok(Self::of(rest))
    }

    fn of(rest: Arc<Rest>) -> Self {
        let joints = rest.inverse_binds.len();
        Self {
            limited: None,
            vertices: Vec::new(),
            matrices: Arc::new(vec![Mat4::IDENTITY; joints]),
            normals: vec![Mat4::IDENTITY; joints],
            max_influences: 4,
            posed: false,
            mixes: Vec::new(),
            rest,
        }
    }

    /// The same number for all whose unposed mesh, bones and influences are
    /// the same ones.
    pub fn id(&self) -> u64 {
        self.rest.id * 8 + self.max_influences as u64
    }

    /// Forget the last pose: the next `deform` gives vertices even when no
    /// bone moved (the mesh was uploaded anew).
    pub fn reset(&mut self) {
        self.posed = false;
    }

    pub fn joint_count(&self) -> usize {
        self.rest.inverse_binds.len()
    }

    /// Use at most `count` (1..=4) bones per vertex, the strongest ones,
    /// renormalized (Unity's Skinned Mesh Renderer quality).
    /// Whether that changes anything.
    pub fn set_max_influences(&mut self, count: usize) -> bool {
        let count = count.clamp(1, 4);
        if count == self.max_influences {
            return false;
        }
        self.max_influences = count;
        self.posed = false;
        let limit = |source: &Influence| {
            let mut order = [0usize, 1, 2, 3];
            order.sort_by(|a, b| source.weights[*b].total_cmp(&source.weights[*a]));
            let mut limited = Influence {
                joints: source.joints,
                weights: [0.0; 4],
            };
            for &slot in &order[..count] {
                limited.weights[slot] = source.weights[slot];
            }
            let total: f32 = limited.weights.iter().sum();
            if total <= 1e-6 {
                return *source;
            }
            for weight in &mut limited.weights {
                *weight /= total;
            }
            limited
        };
        self.limited = (count < 4).then(|| self.rest.influences.iter().map(limit).collect());
        true
    }

    /// Box around the bind pose in the mesh's space: (min, max).
    pub fn bind_bounds(&self) -> (Vec3, Vec3) {
        self.rest.bounds
    }

    pub fn vertices(&self) -> &[axiom_assets::Vertex] {
        if self.vertices.is_empty() {
            self.rest.vertices()
        } else {
            &self.vertices
        }
    }

    /// The unposed vertices, and the influences on each.
    pub fn bound(&self) -> (&[axiom_assets::Vertex], &[Influence]) {
        let influences = self.limited.as_ref().unwrap_or(&self.rest.influences);
        (self.rest.vertices(), influences)
    }

    /// A box around the unposed vertices that hang on each joint.
    pub fn joint_boxes(&self) -> Vec<Option<(Vec3, Vec3)>> {
        let mut boxes: Vec<Option<(Vec3, Vec3)>> = vec![None; self.joint_count()];
        let (vertices, influences) = self.bound();
        for (vertex, influence) in vertices.iter().zip(influences) {
            let place = Vec3::from_array(vertex.position);
            for (joint, weight) in influence.joints.iter().zip(&influence.weights) {
                if *weight > 0.0 {
                    let around = boxes[usize::from(*joint)].get_or_insert((place, place));
                    *around = (around.0.min(place), around.1.max(place));
                }
            }
        }
        boxes
    }

    /// The matrices of the joints from the unposed mesh to the posed one,
    /// for a host that skins the vertices itself. None when nothing moved
    /// since the last time, or when a matrix is invalid.
    pub fn pose(&mut self, mesh_world: Mat4, joint_worlds: &[Mat4]) -> Option<&[Mat4]> {
        let mut matrices = Vec::with_capacity(joint_worlds.len());
        let placed = place_joints(
            &self.rest.inverse_binds,
            mesh_world,
            joint_worlds,
            &mut matrices,
        );
        (placed && self.take_pose(&Arc::new(matrices))).then_some(&self.matrices[..])
    }

    /// Take the matrices [`place_joints`] worked out, for this mesh or
    /// another one on the same bones; whether they are others than before.
    pub fn take_pose(&mut self, matrices: &Arc<Vec<Mat4>>) -> bool {
        if matrices.len() != self.joint_count() || self.posed && self.matrices == *matrices {
            return false;
        }
        self.matrices = matrices.clone();
        self.posed = true;
        true
    }

    /// From the unposed mesh to each of its joints.
    pub fn inverse_binds(&self) -> &[Mat4] {
        &self.rest.inverse_binds
    }

    /// The shapes the mesh can be given.
    pub fn shapes(&self) -> Option<&MeshShapes> {
        self.rest.shapes.as_deref()
    }

    /// Give it some of its shapes, by their numbers; whether that is
    /// something else than before.
    pub fn mix(&mut self, mixes: &[(u32, f32)]) -> bool {
        let count = self.rest.shapes.as_ref().map_or(0, |own| own.shapes.len());
        let fits = |mix: &&(u32, f32)| (mix.0 as usize) < count && mix.1 != 0.0;
        let same = mixes.iter().filter(fits).eq(self.mixes.iter());
        if !same {
            self.mixes = mixes.iter().filter(fits).copied().collect();
            self.posed = false;
        }
        !same
    }

    pub fn mixes(&self) -> &[(u32, f32)] {
        &self.mixes
    }

    /// The unposed vertices with the shapes it has now.
    fn shaped(&self) -> Option<Vec<axiom_assets::Vertex>> {
        let shapes = self
            .rest
            .shapes
            .as_ref()
            .filter(|_| !self.mixes.is_empty())?;
        let mut vertices = self.rest.vertices().to_vec();
        for (at, weight) in &self.mixes {
            let shape = &shapes.shapes[*at as usize];
            for (place, vertex) in shape.vertices.iter().enumerate() {
                let vertex = &mut vertices[*vertex as usize];
                let add = |to: &mut [f32; 3], by: Option<&[f32; 3]>| {
                    if let Some(by) = by {
                        to.iter_mut()
                            .zip(by)
                            .for_each(|(to, by)| *to += by * weight);
                    }
                };
                add(&mut vertex.position, shape.positions.get(place));
                add(&mut vertex.normal, shape.normals.get(place));
            }
        }
        Some(vertices)
    }

    /// Skin the bind vertices. `joint_worlds` has one matrix per skin joint.
    /// Returns whether the vertices changed: invalid input keeps the
    /// previous ones, and so does a pose equal to the last one.
    pub fn deform(&mut self, mesh_world: Mat4, joint_worlds: &[Mat4]) -> bool {
        self.place(mesh_world, joint_worlds) && self.skin()
    }

    /// Work out the joints' matrices; whether they are others than before.
    fn place(&mut self, mesh_world: Mat4, joint_worlds: &[Mat4]) -> bool {
        if joint_worlds.len() != self.joint_count() {
            return false;
        }
        let to_mesh = mesh_world.inverse();
        if !to_mesh.is_finite() {
            return false;
        }
        let mut moved = !std::mem::replace(&mut self.posed, false);
        let matrices = Arc::make_mut(&mut self.matrices);
        for (index, world) in joint_worlds.iter().enumerate() {
            let matrix = to_mesh * *world * self.rest.inverse_binds[index];
            moved |= matrices[index] != matrix;
            matrices[index] = matrix;
        }
        if !moved {
            self.posed = true;
        }
        moved
    }

    fn skin(&mut self) -> bool {
        for (normal, matrix) in self.normals.iter_mut().zip(self.matrices.iter()) {
            *normal = matrix.inverse().transpose();
        }
        if self
            .matrices
            .iter()
            .chain(&self.normals)
            .any(|matrix| !matrix.is_finite())
        {
            return false;
        }
        if self.vertices.is_empty() {
            self.vertices = self.rest.vertices().to_vec();
        }
        let influences = self.limited.as_ref().unwrap_or(&self.rest.influences);
        let shaped = self.shaped();
        let unposed = shaped.as_deref().unwrap_or(self.rest.vertices());
        let bound = unposed.iter().zip(influences);
        for ((bind, influence), target) in bound.zip(&mut self.vertices) {
            let mut position = Vec3::ZERO;
            let mut normal = Vec3::ZERO;
            for (&joint, &weight) in influence.joints.iter().zip(&influence.weights) {
                if weight == 0.0 {
                    continue;
                }
                let joint = usize::from(joint);
                position +=
                    self.matrices[joint].transform_point3(Vec3::from_array(bind.position)) * weight;
                normal +=
                    self.normals[joint].transform_vector3(Vec3::from_array(bind.normal)) * weight;
            }
            let normal = normal.try_normalize().unwrap_or(Vec3::Y);
            if position.is_finite() && position.abs().max_element() <= 1e6 {
                target.position = position.to_array();
                target.normal = normal.to_array();
            }
        }
        self.posed = true;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rig() -> Rig {
        let node = |name: &str, parent: Option<usize>, x: f32| RigNode {
            name: name.into(),
            parent,
            translation: Vec3::new(x, 0.0, 0.0),
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        };
        Rig::new(vec![
            node("Model", None, 0.0),
            node("Armature", Some(0), 0.0),
            node("Hips", Some(1), 0.0),
            node("Arm", Some(2), 1.0),
        ])
        .unwrap()
    }

    fn clip() -> ModelClip {
        ModelClip {
            version: 1,
            name: "Wave".into(),
            duration: 1.0,
            channels: vec![
                Channel {
                    path: "Armature/Hips".into(),
                    property: Property::Rotation,
                    interpolation: Interpolation::Linear,
                    times: vec![0.0, 1.0],
                    values: vec![
                        [0.0, 0.0, 0.0, 1.0],
                        Quat::from_rotation_z(std::f32::consts::FRAC_PI_2).to_array(),
                    ],
                },
                Channel {
                    path: "Armature/Missing".into(),
                    property: Property::Translation,
                    interpolation: Interpolation::Step,
                    times: vec![0.0],
                    values: vec![[0.0; 4]],
                },
            ],
            skeleton: Vec::new(),
            avatar: None,
            ..Default::default()
        }
    }

    #[test]
    fn paths_bind_and_poses_follow_the_clip() {
        let rig = rig();
        assert_eq!(rig.find("Armature/Hips/Arm"), Some(3));
        assert_eq!(rig.find(""), Some(0));
        assert_eq!(rig.find("Hips"), None);
        assert_eq!(rig.path(3), "Armature/Hips/Arm");
        // Clips from another export of the skeleton find bones by name.
        assert_eq!(rig.find_loose("mixamorig:Hips/mixamorig:arm"), Some(3));
        assert_eq!(rig.find_loose("Other/Hips"), Some(2));
        assert_eq!(rig.find_loose("Nope"), None);
        let bound = BoundClip::bind(clip(), &rig).unwrap();
        assert_eq!(bound.missing(), 1);
        let mut pose = Pose::new(&rig);
        assert!((pose.matrix(3).unwrap().w_axis.x - 1.0).abs() < 1e-5);
        pose.evaluate(&rig, Some(&bound), 1.0);
        // Hips turned 90° about Z: the arm now points along +Y.
        let arm = pose.matrix(3).unwrap().w_axis;
        assert!(arm.x.abs() < 1e-5 && (arm.y - 1.0).abs() < 1e-5, "{arm:?}");
        pose.evaluate(&rig, Some(&bound), 0.5);
        let half = pose.matrix(3).unwrap().w_axis;
        assert!((half.x - half.y).abs() < 1e-4, "slerp halfway: {half:?}");
        let mut bad = clip();
        bad.channels[0].times = vec![0.5, 0.2];
        assert!(bad.validate().is_err());
        assert!(Rig::new(vec![]).is_err());
        let text = serde_json::to_vec(&clip()).unwrap();
        assert_eq!(ModelClip::from_json(&text).unwrap(), clip());
    }

    /// A humanoid: (name, parent, local translation, local rotation).
    fn humanoid(
        names: [&str; 17],
        height: f32,
        arm_drop: f32,
    ) -> Vec<(String, Option<usize>, Vec3, Quat)> {
        let h = height;
        let down = |side: f32| Quat::from_rotation_z(-side * arm_drop);
        let bones: [(usize, Option<usize>, Vec3, Quat); 17] = [
            (0, None, Vec3::new(0.0, h, 0.0), Quat::IDENTITY),
            (1, Some(0), Vec3::new(0.0, 0.1 * h, 0.0), Quat::IDENTITY),
            (2, Some(1), Vec3::new(0.0, 0.2 * h, 0.0), Quat::IDENTITY),
            (3, Some(2), Vec3::new(0.0, 0.2 * h, 0.0), Quat::IDENTITY),
            (4, Some(3), Vec3::new(0.0, 0.1 * h, 0.0), Quat::IDENTITY),
            (5, Some(2), Vec3::new(0.1 * h, 0.15 * h, 0.0), down(1.0)),
            (6, Some(5), Vec3::new(0.25 * h, 0.0, 0.0), Quat::IDENTITY),
            (7, Some(6), Vec3::new(0.25 * h, 0.0, 0.0), Quat::IDENTITY),
            (8, Some(2), Vec3::new(-0.1 * h, 0.15 * h, 0.0), down(-1.0)),
            (9, Some(8), Vec3::new(-0.25 * h, 0.0, 0.0), Quat::IDENTITY),
            (10, Some(9), Vec3::new(-0.25 * h, 0.0, 0.0), Quat::IDENTITY),
            (11, Some(0), Vec3::new(0.1 * h, 0.0, 0.0), Quat::IDENTITY),
            (12, Some(11), Vec3::new(0.0, -0.45 * h, 0.0), Quat::IDENTITY),
            (13, Some(12), Vec3::new(0.0, -0.45 * h, 0.0), Quat::IDENTITY),
            (14, Some(0), Vec3::new(-0.1 * h, 0.0, 0.0), Quat::IDENTITY),
            (15, Some(14), Vec3::new(0.0, -0.45 * h, 0.0), Quat::IDENTITY),
            (16, Some(15), Vec3::new(0.0, -0.45 * h, 0.0), Quat::IDENTITY),
        ];
        bones
            .into_iter()
            .map(|(index, parent, translation, rotation)| {
                (names[index].to_owned(), parent, translation, rotation)
            })
            .collect()
    }

    #[test]
    fn clips_retarget_onto_other_humanoids() {
        let mixamo = [
            "Hips",
            "Spine",
            "Spine2",
            "Neck",
            "Head",
            "LeftArm",
            "LeftForeArm",
            "LeftHand",
            "RightArm",
            "RightForeArm",
            "RightHand",
            "LeftUpLeg",
            "LeftLeg",
            "LeftFoot",
            "RightUpLeg",
            "RightLeg",
            "RightFoot",
        ]
        .map(|name| format!("mixamorig:{name}"));
        let mixamo: [&str; 17] = std::array::from_fn(|i| mixamo[i].as_str());
        let unreal = [
            "pelvis",
            "spine_01",
            "spine_03",
            "neck_01",
            "head",
            "upperarm_l",
            "lowerarm_l",
            "hand_l",
            "upperarm_r",
            "lowerarm_r",
            "hand_r",
            "thigh_l",
            "calf_l",
            "foot_l",
            "thigh_r",
            "calf_r",
            "foot_r",
        ];
        // Source: T-pose, 1 m hips. Target: A-pose (arms 45° down), 0.5 m.
        let source = humanoid(mixamo, 1.0, 0.0);
        let mut skeleton = Vec::new();
        let mut paths: Vec<String> = Vec::new();
        for (name, parent, translation, rotation) in &source {
            let path = match parent {
                Some(parent) => format!("{}/{name}", paths[*parent]),
                None => name.clone(),
            };
            skeleton.push(RestBone {
                path: path.clone(),
                parent: *parent,
                translation: translation.to_array(),
                rotation: rotation.to_array(),
                scale: [1.0; 3],
            });
            paths.push(path);
        }
        let lowered = Quat::from_rotation_z(-std::f32::consts::FRAC_PI_4);
        let clip = ModelClip {
            version: 1,
            name: "Wave".into(),
            duration: 1.0,
            channels: vec![
                Channel {
                    path: paths[5].clone(),
                    property: Property::Rotation,
                    interpolation: Interpolation::Linear,
                    times: vec![0.0, 1.0],
                    values: vec![[0.0, 0.0, 0.0, 1.0], lowered.to_array()],
                },
                Channel {
                    path: paths[0].clone(),
                    property: Property::Translation,
                    interpolation: Interpolation::Linear,
                    times: vec![0.0, 1.0],
                    values: vec![[0.0, 1.0, 0.0, 0.0], [0.0, 1.0, 0.5, 0.0]],
                },
            ],
            skeleton,
            avatar: None,
            ..Default::default()
        };
        let mut nodes = vec![RigNode {
            name: "Hero".into(),
            parent: None,
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        }];
        for (name, parent, translation, rotation) in
            humanoid(unreal, 0.5, std::f32::consts::FRAC_PI_4)
        {
            nodes.push(RigNode {
                name,
                parent: Some(parent.map_or(0, |parent| parent + 1)),
                translation,
                rotation,
                scale: Vec3::ONE,
            });
        }
        let rig = Rig::new(nodes).unwrap();
        let bound = BoundClip::bind(clip.clone(), &rig).unwrap();
        assert!(bound.retargeted());
        assert!(bound.mapped() >= 15, "{}", bound.mapped());
        let mut pose = Pose::new(&rig);
        let direction = |pose: &Pose, from: usize, to: usize| {
            (pose.matrix(to).unwrap().w_axis - pose.matrix(from).unwrap().w_axis)
                .truncate()
                .normalize()
        };
        // At the clip's start (source T-pose) the A-posed target holds its
        // arms out level, like the source.
        pose.evaluate(&rig, Some(&bound), 0.0);
        let arm = direction(&pose, 6, 7);
        assert!((arm - Vec3::X).length() < 1e-3, "{arm:?}");
        let right = direction(&pose, 9, 10);
        assert!((right + Vec3::X).length() < 1e-3, "{right:?}");
        // Lowered 45° in the source: the same direction in the target.
        pose.evaluate(&rig, Some(&bound), 1.0);
        let arm = direction(&pose, 6, 7);
        let expected = lowered * Vec3::X;
        assert!((arm - expected).length() < 1e-3, "{arm:?} vs {expected:?}");
        // The hips move half as far on a half-height body.
        let hips = pose.matrix(1).unwrap().w_axis;
        assert!(
            (hips.y - 0.5).abs() < 1e-3 && (hips.z - 0.25).abs() < 1e-3,
            "{hips:?}"
        );
        // The source's own skeleton plays the clip as is.
        let mut own = vec![RigNode {
            name: "Copy".into(),
            parent: None,
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        }];
        for (name, parent, translation, rotation) in &source {
            own.push(RigNode {
                name: name.clone(),
                parent: Some(parent.map_or(0, |parent| parent + 1)),
                translation: *translation,
                rotation: *rotation,
                scale: Vec3::ONE,
            });
        }
        let own = Rig::new(own).unwrap();
        let direct = BoundClip::bind(clip, &own).unwrap();
        assert!(!direct.retargeted() && direct.missing() == 0);
    }

    #[test]
    fn clocks_loop_clamp_and_stop() {
        let mut clock = Clock {
            time: 0.0,
            speed: 1.0,
            looping: true,
            playing: true,
            wrap: Wrap::Default,
        };
        clock.advance(2.5, 1.0);
        assert!((clock.time - 0.5).abs() < 1e-5);
        clock.looping = false;
        clock.advance(1.0, 1.0);
        assert!(!clock.playing && clock.time == 1.0);
        clock.speed = -1.0;
        clock.playing = true;
        clock.advance(5.0, 1.0);
        assert!(!clock.playing && clock.time == 0.0);
        // Wrap modes.
        let mut clock = Clock {
            time: 0.0,
            speed: 1.0,
            looping: false,
            playing: true,
            wrap: Wrap::PingPong,
        };
        clock.advance(1.25, 1.0);
        assert!(
            (clock.time - 0.75).abs() < 1e-5 && clock.speed < 0.0,
            "bounced"
        );
        clock.advance(1.0, 1.0);
        assert!(
            (clock.time - 0.25).abs() < 1e-5 && clock.speed > 0.0,
            "and back"
        );
        clock.wrap = Wrap::Once;
        clock.advance(2.0, 1.0);
        assert!(!clock.playing && clock.time == 0.0, "back to the start");
        clock.wrap = Wrap::ClampForever;
        clock.playing = true;
        clock.advance(3.0, 1.0);
        assert!(clock.playing && clock.time == 1.0, "holds the end");
    }

    #[cfg(feature = "skin")]
    #[test]
    fn deformer_skins_vertices_with_joint_worlds() {
        use axiom_assets::Vertex;
        let rig = rig();
        let skin = ModelSkin {
            version: 1,
            joints: vec!["Armature/Hips".into(), "Armature/Hips/Arm".into()],
            inverse_binds: vec![
                Mat4::IDENTITY.to_cols_array(),
                Mat4::from_translation(Vec3::new(-1.0, 0.0, 0.0)).to_cols_array(),
            ],
            influences: vec![
                Influence {
                    joints: [1, 0, 0, 0],
                    weights: [1.0, 0.0, 0.0, 0.0],
                },
                Influence {
                    joints: [0, 0, 0, 0],
                    weights: [0.0; 4],
                },
            ],
        };
        let vertex = |x: f32| Vertex {
            position: [x, 0.0, 0.0],
            normal: [0.0, 1.0, 0.0],
            uv: [0.0; 2],
        };
        let bind = [vertex(2.0), vertex(0.5)];
        let mut deformer = Deformer::new(&skin, &bind).unwrap();
        let joints: Vec<usize> = skin.joints.iter().map(|p| rig.find(p).unwrap()).collect();
        let bound = BoundClip::bind(clip(), &rig).unwrap();
        // The model placed somewhere in the world: results stay mesh-local.
        let placed = Mat4::from_translation(Vec3::new(10.0, 0.0, 3.0));
        let worlds = |pose: &Pose| -> Vec<Mat4> {
            joints
                .iter()
                .map(|&j| placed * pose.matrix(j).unwrap())
                .collect()
        };
        let mut pose = Pose::new(&rig);
        let mesh = placed * pose.matrix(1).unwrap();
        assert!(deformer.deform(mesh, &worlds(&pose)));
        assert!(
            (deformer.vertices()[0].position[0] - 2.0).abs() < 1e-5,
            "bind pose"
        );
        pose.evaluate(&rig, Some(&bound), 1.0);
        assert!(deformer.deform(mesh, &worlds(&pose)));
        let tip = deformer.vertices()[0].position;
        assert!(
            tip[0].abs() < 1e-4 && (tip[1] - 2.0).abs() < 1e-4,
            "{tip:?}"
        );
        let normal = deformer.vertices()[0].normal;
        assert!(
            (normal[0] + 1.0).abs() < 1e-4,
            "normals turn too: {normal:?}"
        );
        assert!(!deformer.deform(mesh, &worlds(&pose)[..1]), "joint count");
        assert!(Deformer::new(&skin, &bind[..1]).is_err());
        let (min, max) = deformer.bind_bounds();
        assert_eq!((min.x, max.x), (0.5, 2.0));
    }

    #[cfg(feature = "skin")]
    #[test]
    fn fewer_bones_per_vertex_keep_the_strongest() {
        use axiom_assets::Vertex;
        let skin = ModelSkin {
            version: 1,
            joints: vec!["A".into(), "B".into()],
            inverse_binds: vec![Mat4::IDENTITY.to_cols_array(); 2],
            influences: vec![Influence {
                joints: [0, 1, 0, 0],
                weights: [0.25, 0.75, 0.0, 0.0],
            }],
        };
        let bind = [Vertex {
            position: [0.0; 3],
            normal: [0.0, 1.0, 0.0],
            uv: [0.0; 2],
        }];
        let mut deformer = Deformer::new(&skin, &bind).unwrap();
        // Bone B moved up by 4: blended 3, alone 4.
        let worlds = [Mat4::IDENTITY, Mat4::from_translation(Vec3::Y * 4.0)];
        assert!(deformer.deform(Mat4::IDENTITY, &worlds));
        assert!((deformer.vertices()[0].position[1] - 3.0).abs() < 1e-5);
        deformer.set_max_influences(1);
        assert!(deformer.deform(Mat4::IDENTITY, &worlds));
        assert!((deformer.vertices()[0].position[1] - 4.0).abs() < 1e-5);
        deformer.set_max_influences(4);
        assert!(deformer.deform(Mat4::IDENTITY, &worlds));
        assert!(
            (deformer.vertices()[0].position[1] - 3.0).abs() < 1e-5,
            "restored"
        );
    }
}
