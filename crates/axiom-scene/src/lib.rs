//! Validated, serializable authoring scenes and cached world transforms.
#![forbid(unsafe_code)]

mod commands;

use axiom_core::{Error, Result};
use glam::{EulerRot, Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::path::{Component, Path};

pub use commands::{scale_schema, ScenePlugin};

/// Most objects of a scene: with more, one tick takes longer than a frame
/// even when nothing moves (`axiom-project/tests/scene_cost.rs`).
pub const MAX_NODES: usize = 100_000;
const MAX_DEPTH: usize = 32;
const MAX_BYTES: u64 = 16 * 1024 * 1024;

/// The valid magnitude of each scale axis; a negative axis mirrors.
pub const SCALE_RANGE: std::ops::RangeInclusive<f32> = 0.001..=1000.0;

/// Whether a scale axis is valid: finite, not near zero, at most 1000 in
/// magnitude (negative values mirror, as in Unity).
pub fn valid_scale(axis: f32) -> bool {
    SCALE_RANGE.contains(&axis.abs())
}

/// Clamp a scale axis into the valid range, keeping its sign (zero becomes
/// the smallest positive scale).
pub fn clamp_scale(axis: f32) -> f32 {
    if !axis.is_finite() {
        return 1.0;
    }
    let magnitude = axis.abs().clamp(*SCALE_RANGE.start(), *SCALE_RANGE.end());
    if axis < 0.0 {
        -magnitude
    } else {
        magnitude
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transform {
    pub translation: [f32; 3],
    /// Local angles around X, Y and Z in radians, put together as Unity does
    /// ([`turn`]): Z first, then X, then Y, so Y turns a camera that looks
    /// down without tilting its horizon.
    pub rotation: [f32; 3],
    /// Local scale per axis (Unity's localScale); a negative axis mirrors.
    /// Older files store one number for a uniform scale; it still loads.
    #[serde(deserialize_with = "scale_from_number_or_axes")]
    pub scale: [f32; 3],
}

/// A scale written as `2` (uniform, older files) or `[x, y, z]`.
fn scale_from_number_or_axes<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<[f32; 3], D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Scale {
        Uniform(f32),
        Axes([f32; 3]),
    }
    Ok(match Scale::deserialize(deserializer)? {
        Scale::Uniform(value) => [value; 3],
        Scale::Axes(axes) => axes,
    })
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            translation: [0.0; 3],
            rotation: [0.0; 3],
            scale: [1.0; 3],
        }
    }
}

/// The rotation of angles around X, Y and Z in radians.
pub fn turn([x, y, z]: [f32; 3]) -> Quat {
    Quat::from_euler(EulerRot::YXZ, y, x, z)
}

/// The angles of a rotation, for [`turn`].
pub fn angles(rotation: Quat) -> [f32; 3] {
    let (y, x, z) = rotation.to_euler(EulerRot::YXZ);
    [x, y, z]
}

/// The angles of files up to version 1, which put X last, as they are now:
/// the object stays as it was.
pub fn angles_of_old(rotation: [f32; 3]) -> [f32; 3] {
    let [x, y, z] = rotation;
    // One angle alone is the same in every order.
    if rotation.iter().filter(|angle| **angle != 0.0).count() < 2 {
        return rotation;
    }
    angles(Quat::from_euler(EulerRot::XYZ, x, y, z))
}

impl Transform {
    /// One of a file of this version, as it is now.
    pub fn of_version(self, version: u32) -> Self {
        Self {
            rotation: match version {
                0 | 1 => angles_of_old(self.rotation),
                _ => self.rotation,
            },
            ..self
        }
    }

    /// One number for the scale, for sizes that cannot stretch per axis
    /// (sphere radii, light ranges): the largest axis magnitude.
    pub fn uniform_scale(&self) -> f32 {
        self.scale[0]
            .abs()
            .max(self.scale[1].abs())
            .max(self.scale[2].abs())
    }

    /// Whether every axis has the same scale.
    pub fn is_uniform(&self) -> bool {
        let [x, y, z] = self.scale;
        let tolerance = 1.0e-5 * x.abs().max(1.0);
        (x - y).abs() <= tolerance && (x - z).abs() <= tolerance
    }

    pub fn matrix(&self) -> Result<Mat4> {
        if self
            .translation
            .iter()
            .any(|v| !v.is_finite() || v.abs() > 1e6)
            || self
                .rotation
                .iter()
                .any(|v| !v.is_finite() || v.abs() > 1e6)
            || !self.scale.iter().all(|axis| valid_scale(*axis))
        {
            return Err(Error("invalid local transform".into()));
        }
        let [x, y, z] = self.rotation;
        Ok(Mat4::from_scale_rotation_translation(
            Vec3::from_array(self.scale),
            turn([x, y, z]),
            Vec3::from_array(self.translation),
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub id: u32,
    pub name: String,
    #[serde(default)]
    pub parent: Option<u32>,
    #[serde(default)]
    pub transform: Transform,
    /// Optional asset manifest path relative to the host's asset root.
    #[serde(default)]
    pub asset: Option<String>,
}

/// The version scenes are written in. Version 1 had other angles
/// ([`angles_of_old`]); it is read, and written as the present one.
pub const SCENE_VERSION: u32 = 2;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "AsWritten")]
pub struct Document {
    /// What is in memory is of the present version, whatever is said here.
    #[serde(serialize_with = "present")]
    pub version: u32,
    pub nodes: Vec<Node>,
}

fn present<S: serde::Serializer>(_: &u32, to: S) -> std::result::Result<S::Ok, S::Error> {
    to.serialize_u32(SCENE_VERSION)
}

/// A document as it is in its file.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename = "Document")]
struct AsWritten {
    version: u32,
    nodes: Vec<Node>,
}

impl From<AsWritten> for Document {
    fn from(AsWritten { version, mut nodes }: AsWritten) -> Self {
        for node in &mut nodes {
            node.transform = node.transform.of_version(version);
        }
        let known = (1..=SCENE_VERSION).contains(&version);
        Self {
            version: if known { SCENE_VERSION } else { version },
            nodes,
        }
    }
}

impl Default for Document {
    fn default() -> Self {
        Self {
            version: SCENE_VERSION,
            nodes: Vec::new(),
        }
    }
}

#[derive(Default)]
pub struct Scene {
    document: Document,
    indices: BTreeMap<u32, usize>,
    matrices: Vec<Mat4>,
}

fn append_parent_first(
    id: u32,
    nodes: &BTreeMap<u32, Node>,
    children: &BTreeMap<Option<u32>, Vec<u32>>,
    visited: &mut BTreeSet<u32>,
    output: &mut Vec<Node>,
) -> Result<()> {
    if !visited.insert(id) {
        return Err(Error("hierarchy contains a cycle".into()));
    }
    output.push(
        nodes
            .get(&id)
            .cloned()
            .ok_or_else(|| Error("hierarchy references an unknown node".into()))?,
    );
    if let Some(descendants) = children.get(&Some(id)) {
        for &child in descendants {
            append_parent_first(child, nodes, children, visited, output)?;
        }
    }
    Ok(())
}

impl Scene {
    pub fn new(mut document: Document) -> Result<Self> {
        if !(1..=SCENE_VERSION).contains(&document.version) {
            return Err(Error(format!(
                "the scene is of version {}, this engine reads up to version {SCENE_VERSION}",
                document.version
            )));
        }
        document.version = SCENE_VERSION;
        let count = document.nodes.len();
        if count > MAX_NODES {
            return Err(Error(format!(
                "a scene holds at most {MAX_NODES} objects, this makes {count}"
            )));
        }
        let mut indices: BTreeMap<u32, usize> = BTreeMap::new();
        let mut matrices: Vec<Mat4> = Vec::with_capacity(document.nodes.len());
        let mut depths: Vec<usize> = Vec::with_capacity(document.nodes.len());
        for (index, node) in document.nodes.iter().enumerate() {
            if node.id == 0 || indices.contains_key(&node.id) {
                return Err(Error("duplicate or zero node ID".into()));
            }
            if node.name.trim().is_empty() || node.name.chars().count() > 128 {
                return Err(Error("invalid node name".into()));
            }
            if let Some(asset) = &node.asset {
                if asset.is_empty()
                    || asset.len() > 256
                    || asset.contains('\\')
                    || asset.contains(':')
                    || asset.contains('\0')
                    || Path::new(asset)
                        .components()
                        .any(|part| !matches!(part, Component::Normal(_)))
                {
                    return Err(Error(
                        "asset reference must be a relative manifest path".into(),
                    ));
                }
            }
            let local = node.transform.matrix()?;
            let (matrix, depth) = match node.parent {
                None => (local, 1),
                Some(parent) => {
                    let &parent_index = indices
                        .get(&parent)
                        .ok_or_else(|| Error("parent must exist and precede its child".into()))?;
                    (matrices[parent_index] * local, depths[parent_index] + 1)
                }
            };
            let scales =
                [matrix.x_axis, matrix.y_axis, matrix.z_axis].map(|axis| axis.truncate().length());
            if depth > MAX_DEPTH
                || !matrix.is_finite()
                || !scales.iter().all(|scale| (0.001..=1000.0).contains(scale))
                || matrix.w_axis.truncate().abs().max_element() > 1e6
            {
                return Err(Error(
                    "world transform or hierarchy depth exceeds limits".into(),
                ));
            }
            indices.insert(node.id, index);
            matrices.push(matrix);
            depths.push(depth);
        }
        Ok(Self {
            document,
            indices,
            matrices,
        })
    }

    pub fn document(&self) -> &Document {
        &self.document
    }

    pub fn iter(&self) -> impl Iterator<Item = (&Node, &Mat4)> {
        self.document.nodes.iter().zip(&self.matrices)
    }

    fn index(&self, id: u32) -> Result<usize> {
        self.indices
            .get(&id)
            .copied()
            .ok_or_else(|| Error(format!("unknown scene node: {id}")))
    }

    pub fn world_matrix(&self, id: u32) -> Result<Mat4> {
        Ok(self.matrices[self.index(id)?])
    }

    /// Validate the complete candidate before replacing any live scene state.
    pub fn replace(&mut self, document: Document) -> Result<()> {
        *self = Self::new(document)?;
        Ok(())
    }

    pub fn set_transform(&mut self, id: u32, transform: Transform) -> Result<()> {
        let index = self.index(id)?;
        let mut document = self.document.clone();
        document.nodes[index].transform = transform;
        self.replace(document)
    }

    /// Keep local coordinates; parent must precede the child in document order.
    pub fn reparent(&mut self, id: u32, parent: Option<u32>) -> Result<()> {
        let index = self.index(id)?;
        let mut document = self.document.clone();
        document.nodes[index].parent = parent;
        self.replace(document)
    }

    /// Reparent an object while preserving its complete world pose. The
    /// document is reordered into stable parent-first depth-first order so
    /// moved nodes and their descendants remain valid serialized children.
    pub fn reparent_preserving_world(&mut self, id: u32, parent: Option<u32>) -> Result<()> {
        let index = self.index(id)?;
        let old_parent = self.document.nodes[index].parent;
        if old_parent == parent {
            return Ok(());
        }
        if parent == Some(id) {
            return Err(Error("an object cannot parent itself".into()));
        }
        let mut ancestor = parent;
        while let Some(ancestor_id) = ancestor {
            if ancestor_id == id {
                return Err(Error(
                    "cannot reparent an object beneath its descendant".into(),
                ));
            }
            ancestor = self
                .document
                .nodes
                .get(self.index(ancestor_id)?)
                .and_then(|node| node.parent);
        }

        let world = self.world_matrix(id)?;
        let local = if let Some(parent_id) = parent {
            self.world_matrix(parent_id)?.inverse() * world
        } else {
            world
        };
        if !local.is_finite() {
            return Err(Error(
                "reparent produced a non-finite local transform".into(),
            ));
        }
        let (scale, rotation, translation) = local.to_scale_rotation_translation();
        if !scale.is_finite()
            || !scale.to_array().iter().all(|axis| valid_scale(*axis))
            || !rotation.is_finite()
            || !translation.is_finite()
        {
            return Err(Error(
                "reparent requires a local scale within 0.001..1000 in magnitude".into(),
            ));
        }
        // A rotated parent with a non-uniform scale shears its children;
        // like Unity, the child keeps the closest position, rotation and
        // per-axis scale (exact whenever there is no shear).
        let transform = Transform {
            translation: translation.to_array(),
            rotation: angles(rotation),
            scale: scale.to_array(),
        };
        transform.matrix()?;

        let mut document = self.document.clone();
        let mut children = BTreeMap::<Option<u32>, Vec<u32>>::new();
        for node in &document.nodes {
            children.entry(node.parent).or_default().push(node.id);
        }
        if let Some(siblings) = children.get_mut(&old_parent) {
            siblings.retain(|child| *child != id);
        }
        children.entry(parent).or_default().push(id);

        let moved = document
            .nodes
            .iter_mut()
            .find(|node| node.id == id)
            .ok_or_else(|| Error("unknown scene node".into()))?;
        moved.parent = parent;
        moved.transform = transform;
        let nodes: BTreeMap<u32, Node> = document
            .nodes
            .iter()
            .map(|node| (node.id, node.clone()))
            .collect();

        let roots = children.get(&None).cloned().unwrap_or_default();
        let mut visited = BTreeSet::new();
        let mut ordered = Vec::with_capacity(document.nodes.len());
        for root in roots {
            append_parent_first(root, &nodes, &children, &mut visited, &mut ordered)?;
        }
        if ordered.len() != document.nodes.len() {
            return Err(Error(
                "reparent would orphan nodes or create a cycle".into(),
            ));
        }
        document.nodes = ordered;
        self.replace(document)
    }

    pub fn from_json(bytes: &[u8]) -> Result<Self> {
        if bytes.len() as u64 > MAX_BYTES {
            return Err(Error("scene file exceeds byte limit".into()));
        }
        let document = serde_json::from_slice(bytes).map_err(|error| Error(error.to_string()))?;
        Self::new(document)
    }

    pub fn to_json(&self) -> Result<Vec<u8>> {
        serde_json::to_vec_pretty(&self.document).map_err(|error| Error(error.to_string()))
    }

    /// Host-only file access; never exposed through the scene command registry.
    pub fn load(path: &Path) -> Result<Self> {
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .map_err(|error| Error(error.to_string()))?
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| Error(error.to_string()))?;
        Self::from_json(&bytes)
    }

    /// Create a new file without overwriting an existing scene.
    pub fn save_new(&self, path: &Path) -> Result<()> {
        let bytes = self.to_json()?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(Error("encoded scene exceeds byte limit".into()));
        }
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|error| Error(error.to_string()))?;
        file.write_all(&bytes)
            .map_err(|error| Error(error.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: u32, parent: Option<u32>) -> Node {
        Node {
            id,
            name: format!("Node {id}"),
            parent,
            transform: Transform::default(),
            asset: None,
        }
    }

    fn document() -> Document {
        let mut root = node(1, None);
        root.transform.translation = [10.0, 0.0, 0.0];
        root.transform.scale = [2.0; 3];
        let mut child = node(2, Some(1));
        child.transform.translation = [1.0, 0.0, 0.0];
        Document {
            version: SCENE_VERSION,
            nodes: vec![root, child],
        }
    }

    #[test]
    fn reparent_preserves_world_pose_for_entire_subtree_and_reorders_document() {
        let mut a = node(1, None);
        a.transform = Transform {
            translation: [8.0, 1.0, -2.0],
            rotation: [0.2, 0.7, -0.1],
            scale: [2.0; 3],
        };
        let mut b = node(2, None);
        b.transform = Transform {
            translation: [-3.0, 4.0, 2.0],
            rotation: [-0.4, 0.1, 0.8],
            scale: [0.5; 3],
        };
        let mut child = node(3, Some(1));
        child.transform = Transform {
            translation: [1.0, 2.0, 3.0],
            rotation: [0.4, -0.3, 0.2],
            scale: [1.25; 3],
        };
        let mut leaf = node(4, Some(3));
        leaf.transform.translation = [-2.0, 0.5, 1.0];
        let mut scene = Scene::new(Document {
            version: SCENE_VERSION,
            nodes: vec![a, child, leaf, b],
        })
        .unwrap();
        let before = [
            scene.world_matrix(3).unwrap(),
            scene.world_matrix(4).unwrap(),
        ];
        scene.reparent_preserving_world(3, Some(2)).unwrap();
        assert_eq!(
            scene
                .document()
                .nodes
                .iter()
                .map(|n| n.id)
                .collect::<Vec<_>>(),
            vec![1, 2, 3, 4]
        );
        assert_eq!(scene.document().nodes[2].parent, Some(2));
        for (id, expected) in [(3, before[0]), (4, before[1])] {
            let actual = scene.world_matrix(id).unwrap().to_cols_array();
            let expected = expected.to_cols_array();
            assert!(actual
                .iter()
                .zip(expected)
                .all(|(a, b)| (a - b).abs() < 2.0e-4));
        }
        scene.reparent_preserving_world(3, None).unwrap();
        assert_eq!(scene.document().nodes[2].parent, None);
        let actual = scene.world_matrix(4).unwrap().to_cols_array();
        let expected = before[1].to_cols_array();
        assert!(actual
            .iter()
            .zip(expected)
            .all(|(a, b)| (a - b).abs() < 2.0e-4));
    }

    #[test]
    fn reparent_rejects_self_descendant_and_invalid_operations_atomically() {
        let mut scene = Scene::new(Document {
            version: SCENE_VERSION,
            nodes: vec![node(1, None), node(2, Some(1)), node(3, Some(2))],
        })
        .unwrap();
        let original = scene.document().clone();
        assert!(scene.reparent_preserving_world(1, Some(1)).is_err());
        assert!(scene.reparent_preserving_world(1, Some(3)).is_err());
        assert_eq!(scene.document(), &original);
        scene.reparent_preserving_world(3, Some(1)).unwrap();
        assert_eq!(scene.document().nodes[2].parent, Some(1));
        assert_eq!(
            scene
                .document()
                .nodes
                .iter()
                .map(|n| n.id)
                .collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
    }

    #[test]
    fn scale_is_per_axis_and_old_uniform_files_load() {
        let old: Transform =
            serde_json::from_str(r#"{"translation":[0,0,0],"rotation":[0,0,0],"scale":2}"#)
                .unwrap();
        assert_eq!(old.scale, [2.0; 3]);
        assert!(old.is_uniform());
        let new: Transform =
            serde_json::from_str(r#"{"translation":[0,0,0],"rotation":[0,0,0],"scale":[1,2,3]}"#)
                .unwrap();
        assert_eq!(new.scale, [1.0, 2.0, 3.0]);
        assert!(!new.is_uniform());
        assert_eq!(new.uniform_scale(), 3.0);
        assert_eq!(
            serde_json::to_value(new).unwrap()["scale"],
            serde_json::json!([1.0, 2.0, 3.0])
        );
        let matrix = new.matrix().unwrap();
        assert_eq!(matrix.transform_point3(Vec3::ONE), Vec3::new(1.0, 2.0, 3.0));
        let mut bad = new;
        bad.scale[1] = 0.0;
        assert!(bad.matrix().is_err());
        // A negative axis mirrors.
        let mut mirrored = new;
        mirrored.scale[0] = -1.0;
        assert!(mirrored.matrix().unwrap().determinant() < 0.0);
        assert_eq!(mirrored.uniform_scale(), 3.0);
        assert_eq!(clamp_scale(-5000.0), -1000.0);
        assert_eq!(clamp_scale(-0.0001), -0.001);
        assert_eq!(clamp_scale(0.0), 0.001);

        // A child keeps its world pose under a stretched parent.
        let mut doc = document();
        doc.nodes[0].transform.scale = [2.0, 1.0, 4.0];
        doc.nodes[1].parent = None;
        doc.nodes[1].transform.translation = [12.0, 3.0, 8.0];
        let mut scene = Scene::new(doc).unwrap();
        scene.reparent_preserving_world(2, Some(1)).unwrap();
        let world = scene.world_matrix(2).unwrap().w_axis;
        assert!((world.truncate() - Vec3::new(12.0, 3.0, 8.0)).length() < 1e-4);
        let local = scene.document().nodes[1].transform;
        assert!((local.scale[0] - 0.5).abs() < 1e-5 && (local.scale[2] - 0.25).abs() < 1e-5);
    }

    #[test]
    fn parent_transform_propagates() {
        let mut scene = Scene::new(document()).unwrap();
        assert_eq!(scene.world_matrix(2).unwrap().w_axis.x, 12.0);
        let transform = Transform {
            translation: [3.0, 0.0, 0.0],
            ..Transform::default()
        };
        scene.set_transform(1, transform).unwrap();
        assert_eq!(scene.world_matrix(2).unwrap().w_axis.x, 4.0);
        scene.reparent(2, None).unwrap();
        assert_eq!(scene.world_matrix(2).unwrap().w_axis.x, 1.0);
    }

    #[test]
    fn parent_rotation_applies_to_child() {
        let mut doc = document();
        doc.nodes[0].transform.rotation[1] = std::f32::consts::FRAC_PI_2;
        let p = Scene::new(doc).unwrap().world_matrix(2).unwrap().w_axis;
        assert!((p.x - 10.0).abs() < 1e-5);
        assert!((p.z + 2.0).abs() < 1e-5);
    }

    #[test]
    fn invalid_edits_do_not_replace_state() {
        let mut scene = Scene::new(document()).unwrap();
        assert!(scene.reparent(1, Some(2)).is_err());
        assert!(scene.reparent(2, Some(999)).is_err());
        assert!(scene
            .set_transform(
                1,
                Transform {
                    scale: [0.0; 3],
                    ..Transform::default()
                }
            )
            .is_err());
        assert_eq!(scene.document(), &document());
    }

    #[test]
    fn rejects_duplicates_and_unsafe_references() {
        let mut doc = document();
        doc.nodes[1].id = 1;
        assert!(Scene::new(doc).is_err());
        let mut doc = document();
        doc.nodes[1].asset = Some("../outside.json".into());
        assert!(Scene::new(doc).is_err());
    }

    #[test]
    fn json_roundtrip_and_version() {
        let scene = Scene::new(document()).unwrap();
        let decoded = Scene::from_json(&scene.to_json().unwrap()).unwrap();
        assert_eq!(decoded.document(), scene.document());
        assert_eq!(
            decoded.world_matrix(2).unwrap(),
            scene.world_matrix(2).unwrap()
        );
        assert!(Scene::from_json(br#"{"version":3,"nodes":[]}"#).is_err());
        assert!(scene.to_json().unwrap().starts_with(b"{\n  \"version\": 2"));
    }

    /// An old file is where it was, and a camera that looks up and aside
    /// keeps its horizon.
    #[test]
    fn old_angles_are_the_same_places() {
        let old = |rotation: [f32; 3]| {
            let node = serde_json::json!({"id": 1, "name": "A", "transform": {
                "translation": [0, 0, 0], "rotation": rotation, "scale": 1}});
            let text = serde_json::json!({"version": 1, "nodes": [node]}).to_string();
            Scene::from_json(text.as_bytes()).unwrap()
        };
        for [x, y, z] in [
            [0.5, 0.0, 0.0],
            [0.4, -2.5, 0.0],
            [0.3, 1.2, -2.0],
            [1.4, 0.2, 3.0],
        ] {
            let scene = old([x, y, z]);
            let was = Mat4::from_quat(Quat::from_euler(EulerRot::XYZ, x, y, z));
            assert!(scene.world_matrix(1).unwrap().abs_diff_eq(was, 1e-5));
            // Written and read again nothing moves.
            let again = Scene::from_json(&scene.to_json().unwrap()).unwrap();
            assert_eq!(again.document(), scene.document());
        }
        // One angle is not touched, however large.
        assert_eq!(
            old([0.0, 9.0, 0.0]).document().nodes[0].transform.rotation,
            [0.0, 9.0, 0.0]
        );
        let look = turn([-0.5, 0.8, 0.0]);
        assert!((look * Vec3::X).y.abs() < 1e-6);
        let back = angles(look);
        assert!((back[0] + 0.5).abs() < 1e-5 && (back[1] - 0.8).abs() < 1e-5);
    }
}
