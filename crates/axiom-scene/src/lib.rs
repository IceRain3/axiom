//! Validated, serializable authoring scenes and cached world transforms.
#![forbid(unsafe_code)]

mod commands;

use axiom_core::{Error, Result};
use glam::{EulerRot, Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Component, Path};

pub use commands::ScenePlugin;

pub const MAX_NODES: usize = 4096;
const MAX_DEPTH: usize = 32;
const MAX_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transform {
    pub translation: [f32; 3],
    /// Local XYZ Euler angles in radians.
    pub rotation: [f32; 3],
    /// Positive uniform scale keeps composed transforms free of shear.
    pub scale: f32,
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            translation: [0.0; 3],
            rotation: [0.0; 3],
            scale: 1.0,
        }
    }
}

impl Transform {
    pub fn matrix(&self) -> Result<Mat4> {
        if self
            .translation
            .iter()
            .any(|v| !v.is_finite() || v.abs() > 1e6)
            || self
                .rotation
                .iter()
                .any(|v| !v.is_finite() || v.abs() > 1e6)
            || !(0.001..=1000.0).contains(&self.scale)
        {
            return Err(Error("invalid local transform".into()));
        }
        let [x, y, z] = self.rotation;
        Ok(Mat4::from_scale_rotation_translation(
            Vec3::splat(self.scale),
            Quat::from_euler(EulerRot::XYZ, x, y, z),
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Document {
    pub version: u32,
    pub nodes: Vec<Node>,
}

impl Default for Document {
    fn default() -> Self {
        Self {
            version: 1,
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

impl Scene {
    pub fn new(document: Document) -> Result<Self> {
        if document.version != 1 || document.nodes.len() > MAX_NODES {
            return Err(Error(
                "unsupported scene version or node limit exceeded".into(),
            ));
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
            let scale = matrix.x_axis.truncate().length();
            if depth > MAX_DEPTH
                || !matrix.is_finite()
                || !(0.001..=1000.0).contains(&scale)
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
        root.transform.scale = 2.0;
        let mut child = node(2, Some(1));
        child.transform.translation = [1.0, 0.0, 0.0];
        Document {
            version: 1,
            nodes: vec![root, child],
        }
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
                    scale: 0.0,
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
        assert!(Scene::from_json(br#"{"version":2,"nodes":[]}"#).is_err());
    }
}
