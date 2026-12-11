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
use axiom_core::{Error, Result};
use glam::{Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::Path;

pub const MODEL_CLIP_VERSION: u32 = 1;
pub const MAX_CHANNELS: usize = 2048;
/// Keys across all channels of one clip.
pub const MAX_CLIP_KEYS: usize = 400_000;
pub const MAX_RIG_NODES: usize = 2048;
pub const MAX_SKIN_JOINTS: usize = 256;
const MAX_FILE: u64 = 32 * 1024 * 1024;

pub use crate::Interpolation;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelClip {
    pub version: u32,
    pub name: String,
    pub duration: f32,
    pub channels: Vec<Channel>,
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
        let mut keys = 0usize;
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
        let clip: Self = serde_json::from_slice(bytes)
            .map_err(|error| Error(format!("invalid animation clip: {error}")))?;
        clip.validate()?;
        Ok(clip)
    }

    pub fn load(path: &Path) -> Result<Self> {
        Self::from_json(&read_bounded(path)?)
    }

    pub fn to_json(&self) -> Result<Vec<u8>> {
        self.validate()?;
        serde_json::to_vec(self).map_err(|error| Error(error.to_string()))
    }
}

/// The value of a channel at `time` (clamped to its keys).
fn sample(channel: &Channel, time: f32) -> [f32; 4] {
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

/// A clip resolved against a rig: (rig node, channel) pairs.
#[derive(Debug, Clone)]
pub struct BoundClip {
    clip: ModelClip,
    bindings: Vec<(usize, usize)>,
    missing: usize,
}

impl BoundClip {
    pub fn bind(clip: ModelClip, rig: &Rig) -> Result<Self> {
        clip.validate()?;
        let mut bindings = Vec::with_capacity(clip.channels.len());
        let mut missing = 0;
        for (index, channel) in clip.channels.iter().enumerate() {
            match rig.find(&channel.path) {
                Some(node) => bindings.push((node, index)),
                None => missing += 1,
            }
        }
        Ok(Self {
            clip,
            bindings,
            missing,
        })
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
#[derive(Debug, Clone)]
pub struct Pose {
    translation: Vec<Vec3>,
    rotation: Vec<Quat>,
    scale: Vec<Vec3>,
    matrices: Vec<Mat4>,
}

impl Pose {
    pub fn new(rig: &Rig) -> Self {
        let mut pose = Self {
            translation: vec![Vec3::ZERO; rig.len()],
            rotation: vec![Quat::IDENTITY; rig.len()],
            scale: vec![Vec3::ONE; rig.len()],
            matrices: vec![Mat4::IDENTITY; rig.len()],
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
}

impl Clock {
    pub fn advance(&mut self, seconds: f32, duration: f32) {
        if !self.playing || !seconds.is_finite() {
            return;
        }
        self.time += seconds * self.speed;
        if duration <= 0.0 {
            self.time = 0.0;
        } else if self.looping {
            self.time = self.time.rem_euclid(duration);
        } else if self.time >= duration || self.time <= 0.0 {
            self.time = self.time.clamp(0.0, duration);
            self.playing = false;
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
pub struct Deformer {
    inverse_binds: Vec<Mat4>,
    influences: Vec<Influence>,
    bind: Vec<axiom_assets::Vertex>,
    vertices: Vec<axiom_assets::Vertex>,
    matrices: Vec<Mat4>,
    normals: Vec<Mat4>,
}

#[cfg(feature = "skin")]
impl Deformer {
    pub fn new(skin: &ModelSkin, bind: &[axiom_assets::Vertex]) -> Result<Self> {
        skin.validate()?;
        if skin.influences.len() != bind.len() {
            return Err(Error(format!(
                "skin has {} influences for {} vertices",
                skin.influences.len(),
                bind.len()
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
        let joints = skin.joints.len();
        Ok(Self {
            inverse_binds: skin
                .inverse_binds
                .iter()
                .map(Mat4::from_cols_array)
                .collect(),
            matrices: vec![Mat4::IDENTITY; joints],
            normals: vec![Mat4::IDENTITY; joints],
            influences,
            bind: bind.to_vec(),
            vertices: bind.to_vec(),
        })
    }

    pub fn joint_count(&self) -> usize {
        self.inverse_binds.len()
    }

    pub fn vertices(&self) -> &[axiom_assets::Vertex] {
        &self.vertices
    }

    /// Skin the bind vertices. `joint_worlds` has one matrix per skin joint.
    /// Invalid input keeps the previous vertices and returns false.
    pub fn deform(&mut self, mesh_world: Mat4, joint_worlds: &[Mat4]) -> bool {
        if joint_worlds.len() != self.inverse_binds.len() {
            return false;
        }
        let to_mesh = mesh_world.inverse();
        if !to_mesh.is_finite() {
            return false;
        }
        for (index, world) in joint_worlds.iter().enumerate() {
            let matrix = to_mesh * *world * self.inverse_binds[index];
            self.matrices[index] = matrix;
            self.normals[index] = matrix.inverse().transpose();
        }
        if self
            .matrices
            .iter()
            .chain(&self.normals)
            .any(|matrix| !matrix.is_finite())
        {
            return false;
        }
        for ((bind, influence), target) in self
            .bind
            .iter()
            .zip(&self.influences)
            .zip(&mut self.vertices)
        {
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
        }
    }

    #[test]
    fn paths_bind_and_poses_follow_the_clip() {
        let rig = rig();
        assert_eq!(rig.find("Armature/Hips/Arm"), Some(3));
        assert_eq!(rig.find(""), Some(0));
        assert_eq!(rig.find("Hips"), None);
        assert_eq!(rig.path(3), "Armature/Hips/Arm");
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

    #[test]
    fn clocks_loop_clamp_and_stop() {
        let mut clock = Clock {
            time: 0.0,
            speed: 1.0,
            looping: true,
            playing: true,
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
    }
}
