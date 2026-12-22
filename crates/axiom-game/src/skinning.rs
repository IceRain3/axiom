//! Skinned meshes of imported models: a mesh whose manifest names a skin
//! (`.askin`) is deformed on the CPU from its bones' world matrices each
//! time they change. Hosts draw each skinned object with its own GPU mesh.
use axiom_animation::model::{Deformer, ModelSkin};
use axiom_assets::cache::FileCache;
use axiom_assets::Asset;
use axiom_core::{Error, Result};
use glam::Mat4;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

/// Skin files kept parsed: copies of a model share them.
pub type SkinFiles = FileCache<ModelSkin>;

/// One scene node as the skin binder sees it.
#[derive(Debug, Clone, Copy)]
pub struct SkinNode<'a> {
    pub id: u32,
    pub parent: Option<u32>,
    pub name: &'a str,
}

pub struct SkinnedMesh {
    pub node: u32,
    /// Bone node of each skin joint.
    pub joints: Vec<u32>,
    skin: Arc<ModelSkin>,
    deformer: Deformer,
    worlds: Vec<Mat4>,
}

impl SkinnedMesh {
    /// Bind `asset` on `node` to its bones. The bones are looked up by path
    /// from the nearest ancestor (or the node itself) that holds them all.
    pub fn bind(
        root: &Path,
        nodes: &[SkinNode<'_>],
        node: u32,
        asset: &Asset,
        files: &mut SkinFiles,
    ) -> Result<Option<Self>> {
        let Some(path) = &asset.material.skin else {
            return Ok(None);
        };
        let skin = Self::file(root, path, files)?;
        let joints = resolve_joints(nodes, node, &skin.joints)
            .ok_or_else(|| Error(format!("{path}: the model's bones were not found")))?;
        let deformer = Deformer::new(&skin, &asset.mesh.vertices)
            .map_err(|error| Error(format!("{path}: {}", error.0)))?;
        Ok(Some(Self {
            node,
            worlds: vec![Mat4::IDENTITY; joints.len()],
            joints,
            skin,
            deformer,
        }))
    }

    fn file(root: &Path, path: &str, files: &mut SkinFiles) -> Result<Arc<ModelSkin>> {
        let file = || axiom_assets::resolve_file(root, Path::new(path));
        files.get(
            root,
            path,
            || Ok(vec![file()?]),
            || {
                ModelSkin::load(&file()?)
                    .map(Arc::new)
                    .map_err(|error| Error(format!("{path}: {}", error.0)))
            },
        )
    }

    /// Look the bones up again after the hierarchy changed. False when this
    /// mesh cannot be kept: another skin file, or the bones are gone.
    pub fn rebind(
        &mut self,
        root: &Path,
        nodes: &[SkinNode<'_>],
        asset: &Asset,
        files: &mut SkinFiles,
    ) -> bool {
        let same = asset.material.skin.as_ref().is_some_and(|path| {
            Self::file(root, path, files).is_ok_and(|skin| Arc::ptr_eq(&skin, &self.skin))
        });
        if !same {
            return false;
        }
        let Some(joints) = resolve_joints(nodes, self.node, &self.skin.joints) else {
            return false;
        };
        self.joints = joints;
        true
    }

    /// The mesh was uploaded anew: the next `deform` gives its vertices
    /// even when no bone moved.
    pub fn reset(&mut self) {
        self.deformer.reset();
    }

    /// Deform from current world matrices. Returns whether the vertices
    /// changed: not when nothing moved since the last time, nor when a bone
    /// or the mesh has no valid matrix.
    pub fn deform(&mut self, world: impl Fn(u32) -> Option<Mat4>) -> bool {
        let Some(mesh) = world(self.node) else {
            return false;
        };
        for (target, joint) in self.worlds.iter_mut().zip(&self.joints) {
            match world(*joint) {
                Some(matrix) => *target = matrix,
                None => return false,
            }
        }
        self.deformer.deform(mesh, &self.worlds)
    }

    pub fn vertices(&self) -> &[axiom_assets::Vertex] {
        self.deformer.vertices()
    }

    /// Bones per vertex: 1, 2 or 4 (Skinned Mesh Renderer quality).
    pub fn set_max_influences(&mut self, count: usize) {
        self.deformer.set_max_influences(count);
    }

    /// The bind pose's box in the mesh node's space: (min, max).
    pub fn bind_bounds(&self) -> (glam::Vec3, glam::Vec3) {
        self.deformer.bind_bounds()
    }

    /// Nodes whose world matrices the deformation reads.
    pub fn inputs(&self) -> impl Iterator<Item = u32> + '_ {
        std::iter::once(self.node).chain(self.joints.iter().copied())
    }
}

/// Joint node ids for `paths`, from the nearest ancestor of `node` (or
/// `node` itself) under which every path resolves.
pub fn resolve_joints(nodes: &[SkinNode<'_>], node: u32, paths: &[String]) -> Option<Vec<u32>> {
    let mut children: BTreeMap<u32, Vec<&SkinNode<'_>>> = BTreeMap::new();
    let mut parents = BTreeMap::new();
    for candidate in nodes {
        parents.insert(candidate.id, candidate.parent);
        if let Some(parent) = candidate.parent {
            children.entry(parent).or_default().push(candidate);
        }
    }
    let find = |start: u32, path: &str| -> Option<u32> {
        let mut current = start;
        for part in path.split('/').filter(|part| !part.is_empty()) {
            current = children
                .get(&current)?
                .iter()
                .find(|child| child.name == part)?
                .id;
        }
        Some(current)
    };
    let mut start = Some(node);
    let mut depth = 0;
    while let Some(root) = start {
        if let Some(joints) = paths
            .iter()
            .map(|path| find(root, path))
            .collect::<Option<Vec<_>>>()
        {
            return Some(joints);
        }
        depth += 1;
        if depth > 256 {
            break;
        }
        start = parents.get(&root).copied().flatten();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joints_resolve_from_the_nearest_ancestor_holding_them() {
        let node = |id, parent, name| SkinNode { id, parent, name };
        let nodes = [
            node(1, None, "Hero"),
            node(2, Some(1), "Root"),
            node(3, Some(2), "Joint"),
            node(4, Some(1), "Mesh"),
            node(5, None, "Other"),
        ];
        let paths = vec!["Root".to_owned(), "Root/Joint".to_owned()];
        assert_eq!(resolve_joints(&nodes, 4, &paths), Some(vec![2, 3]));
        assert_eq!(resolve_joints(&nodes, 5, &paths), None);
        assert_eq!(resolve_joints(&nodes, 4, &["Nope".to_owned()]), None);
    }
}
