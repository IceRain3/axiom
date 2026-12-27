//! Skinned meshes of imported models: a mesh whose manifest names a skin
//! (`.askin`) is deformed on the CPU from its bones' world matrices each
//! time they change. Hosts draw each skinned object with its own GPU mesh.
use axiom_animation::model::{Deformer, ModelSkin};
use axiom_assets::cache::{FileCache, SharedFiles};
use axiom_assets::Asset;
use axiom_core::{Error, Result};
use glam::Mat4;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, LazyLock};

/// Skin files kept parsed: copies of a model share them.
pub type SkinFiles = FileCache<ModelSkin>;

/// One scene node as the skin binder sees it.
#[derive(Debug, Clone, Copy)]
pub struct SkinNode<'a> {
    pub id: u32,
    pub parent: Option<u32>,
    pub name: &'a str,
}

/// See [`SkinnedMesh::read`].
pub struct ReadSkin {
    _skin: Arc<ModelSkin>,
    _unposed: Deformer,
}

pub struct SkinnedMesh {
    pub node: u32,
    /// Bone node of each skin joint.
    pub joints: Vec<u32>,
    skin: Arc<ModelSkin>,
    deformer: Deformer,
    worlds: Vec<Mat4>,
    /// The uploaded mesh that has its bones.
    #[cfg(feature = "render")]
    bound: Option<u32>,
}

impl SkinnedMesh {
    /// Bind `asset` on `node` to its bones. The bones are looked up by path
    /// from the nearest ancestor (or the node itself) that holds them all.
    pub fn bind(
        root: &Path,
        nodes: &[SkinNode<'_>],
        node: u32,
        asset: &Arc<Asset>,
        files: &mut SkinFiles,
    ) -> Result<Option<Self>> {
        if asset.material.skin.is_none() {
            return Ok(None);
        }
        Self::bind_in(root, &BoneTree::new(nodes), node, asset, files)
    }

    /// [`Self::bind`] for one of many objects of the same hierarchy.
    pub fn bind_in(
        root: &Path,
        tree: &BoneTree,
        node: u32,
        asset: &Arc<Asset>,
        files: &mut SkinFiles,
    ) -> Result<Option<Self>> {
        let Some(path) = &asset.material.skin else {
            return Ok(None);
        };
        let skin = Self::file(root, path, files)?;
        let joints = tree
            .joints(node, &skin.joints)
            .map_err(|bone| Error(format!("{path}: the object has no bone {bone}")))?;
        let deformer = Deformer::shared(&skin, asset)
            .map_err(|error| Error(format!("{path}: {}", error.0)))?;
        Ok(Some(Self {
            node,
            worlds: vec![Mat4::IDENTITY; joints.len()],
            joints,
            skin,
            deformer,
            #[cfg(feature = "render")]
            bound: None,
        }))
    }

    /// Read what [`Self::bind`] needs of an asset, off the frame: it is there
    /// at once while this is kept.
    pub fn read(root: &Path, asset: &Arc<Asset>) -> Result<Option<ReadSkin>> {
        let Some(path) = &asset.material.skin else {
            return Ok(None);
        };
        let skin = Self::file(root, path, &mut SkinFiles::default())?;
        let unposed = Deformer::shared(&skin, asset)
            .map_err(|error| Error(format!("{path}: {}", error.0)))?;
        Ok(Some(ReadSkin {
            _skin: skin,
            _unposed: unposed,
        }))
    }

    fn file(root: &Path, path: &str, files: &mut SkinFiles) -> Result<Arc<ModelSkin>> {
        let file = || axiom_assets::resolve_file(root, Path::new(path));
        files.get(
            root,
            path,
            || Ok(vec![file()?]),
            || {
                static SHARED: LazyLock<SharedFiles<ModelSkin>> = LazyLock::new(Default::default);
                let file = file()?;
                SHARED.get(&file, || {
                    let skin = ModelSkin::load(&file)
                        .map_err(|error| Error(format!("{path}: {}", error.0)))?;
                    Ok((skin, Vec::new()))
                })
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
        #[cfg(feature = "render")]
        {
            self.bound = None;
        }
    }

    /// Deform from current world matrices. Returns whether the vertices
    /// changed: not when nothing moved since the last time, nor when a bone
    /// or the mesh has no valid matrix.
    pub fn deform(&mut self, world: impl Fn(u32) -> Option<Mat4>) -> bool {
        self.look_up(world)
            .is_some_and(|mesh| self.deformer.deform(mesh, &self.worlds))
    }

    /// Where the bones are now; the matrix of the mesh.
    fn look_up(&mut self, world: impl Fn(u32) -> Option<Mat4>) -> Option<Mat4> {
        let mesh = world(self.node)?;
        for (target, joint) in self.worlds.iter_mut().zip(&self.joints) {
            *target = world(*joint)?;
        }
        Some(mesh)
    }

    /// Show the mesh `handle` as its bones are now: the graphics card works
    /// the vertices out, or the processor where the card cannot. Whether it
    /// looks different.
    #[cfg(feature = "render")]
    pub fn show(
        &mut self,
        renderer: &mut axiom_render::gpu3d::Renderer3d,
        handle: u32,
        world: impl Fn(u32) -> Option<Mat4>,
    ) -> Result<bool> {
        if !renderer.can_skin() {
            let changed = self.deform(world);
            if changed {
                renderer.update_mesh_vertices(handle, self.vertices())?;
            }
            return Ok(changed);
        }
        let Some(mesh) = self.look_up(world) else {
            return Ok(false);
        };
        if self.bound != Some(handle) && renderer.bind_known_skin(handle, self.deformer.id())? {
            self.bound = Some(handle);
        }
        if self.bound != Some(handle) {
            let (vertices, influences) = self.deformer.bound();
            let influences: Vec<_> = influences.iter().map(|i| (i.joints, i.weights)).collect();
            let binding = axiom_render::gpu3d::SkinBinding {
                influences: &influences,
                joints: self.deformer.joint_count(),
                boxes: self.deformer.joint_boxes(),
                id: self.deformer.id(),
            };
            renderer.bind_skin(handle, vertices, &binding)?;
            self.bound = Some(handle);
        }
        let Some(bones) = self.deformer.pose(mesh, &self.worlds) else {
            return Ok(false);
        };
        renderer.pose_mesh(handle, bones)?;
        Ok(true)
    }

    pub fn vertices(&self) -> &[axiom_assets::Vertex] {
        self.deformer.vertices()
    }

    /// Bones per vertex: 1, 2 or 4 (Skinned Mesh Renderer quality).
    pub fn set_max_influences(&mut self, count: usize) {
        if self.deformer.set_max_influences(count) {
            self.reset();
        }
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

/// The objects of a scene by their parents and names, to find bones in.
pub struct BoneTree {
    children: HashMap<u32, Vec<(String, u32)>>,
    parents: HashMap<u32, Option<u32>>,
}

impl BoneTree {
    pub fn new(nodes: &[SkinNode<'_>]) -> Self {
        let mut children: HashMap<u32, Vec<(String, u32)>> = HashMap::new();
        let mut parents = HashMap::new();
        for node in nodes {
            parents.insert(node.id, node.parent);
            if let Some(parent) = node.parent {
                let named = (node.name.to_owned(), node.id);
                children.entry(parent).or_default().push(named);
            }
        }
        Self { children, parents }
    }

    fn find(&self, start: u32, path: &str) -> Option<u32> {
        let mut parts = path.split('/').filter(|part| !part.is_empty());
        parts.try_fold(start, |current, part| {
            let mut children = self.children.get(&current)?.iter();
            children.find(|(name, _)| name == part).map(|(_, id)| *id)
        })
    }

    /// Joint node ids for `paths`, from the nearest ancestor of `node` (or
    /// `node` itself) under which every path resolves. Else the first bone
    /// that is missing where most of them are.
    pub fn joints(&self, node: u32, paths: &[String]) -> std::result::Result<Vec<u32>, String> {
        let mut start = Some(node);
        let mut best: Option<(usize, &String)> = None;
        for _ in 0..=256 {
            let Some(root) = start else {
                break;
            };
            let found: Vec<Option<u32>> = paths.iter().map(|path| self.find(root, path)).collect();
            let Some(missing) = found.iter().position(Option::is_none) else {
                return Ok(found.into_iter().flatten().collect());
            };
            let there = found.iter().flatten().count();
            if best.is_none_or(|(most, _)| there > most) {
                best = Some((there, &paths[missing]));
            }
            start = self.parents.get(&root).copied().flatten();
        }
        Err(best.map(|(_, path)| path.clone()).unwrap_or_default())
    }
}

/// [`BoneTree::joints`] for one mesh.
pub fn resolve_joints(nodes: &[SkinNode<'_>], node: u32, paths: &[String]) -> Option<Vec<u32>> {
    BoneTree::new(nodes).joints(node, paths).ok()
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

    /// A bar of three bones with a child that is stretched: the graphics
    /// card and the processor bend it alike, and it is culled by where it
    /// is.
    #[cfg(feature = "render")]
    #[test]
    fn the_graphics_card_bends_as_the_processor_does() {
        use axiom_render::gpu3d::{GpuContext, Renderer3d};
        use axiom_render::scene3d::{Camera3d, Instance3d};
        use glam::{Quat, Vec3};
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let root = std::env::temp_dir().join(format!("axiom-bend-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let mut asset = axiom_assets::builtin::Primitive::Capsule.asset().unwrap();
        asset.material.skin = Some("bar.askin".into());
        let joints = 3;
        let influences: Vec<serde_json::Value> = asset
            .mesh
            .vertices
            .iter()
            .map(|vertex| {
                let at = (vertex.position[1] + 1.0).clamp(0.0, 1.99);
                let (low, share) = (at as u32, at.fract());
                serde_json::json!({"joints": [low, low + 1, 0, 0],
                    "weights": [1.0 - share, share, 0.0, 0.0]})
            })
            .collect();
        let skin = serde_json::json!({
            "version": 1, "joints": ["A", "A/B", "A/B/C"],
            "inverse_binds": (0..joints).map(|at| Mat4::from_translation(Vec3::Y * (1.0 - at as f32))
                .to_cols_array()).collect::<Vec<_>>(),
            "influences": influences,
        });
        std::fs::write(root.join("bar.askin"), skin.to_string()).unwrap();
        let node = |id, parent, name| SkinNode { id, parent, name };
        let nodes = [
            node(1, None, "Bar"),
            node(2, Some(1), "A"),
            node(3, Some(2), "B"),
            node(4, Some(3), "C"),
        ];
        let asset = Arc::new(asset);
        let bind = || {
            let mut files = SkinFiles::default();
            SkinnedMesh::bind(&root, &nodes, 1, &asset, &mut files)
                .unwrap()
                .unwrap()
        };
        let world = |bend: f32, aside: f32| {
            let start = Mat4::from_translation(Vec3::new(aside, -1.0, 0.0));
            let turn =
                |angle| Mat4::from_rotation_translation(Quat::from_rotation_z(angle), Vec3::Y);
            let b = start * turn(bend);
            let c = b * turn(bend) * Mat4::from_scale(Vec3::new(1.5, 1.0, 0.5));
            move |id| Some([Mat4::IDENTITY, start, b, c][id as usize - 1])
        };
        let format = axiom_render::gpu3d::wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        assert!(renderer.can_skin());
        let instance = Instance3d {
            model: Mat4::IDENTITY.to_cols_array_2d(),
            color: [1.0; 4],
            values: [0.0; 4],
        };
        let camera = Camera3d {
            eye: [0.0, 0.0, 6.0],
            target: [0.0; 3],
            ..Default::default()
        };
        let draw = |renderer: &mut Renderer3d, handle| {
            let mut target = None;
            renderer
                .render_to(&mut target, [96, 96], &[(handle, &[instance])], &camera)
                .unwrap();
            let visible = renderer.stats().visible;
            (context.read_pixels(target.unwrap().texture()), visible)
        };
        let (mut by_card, mut by_processor) = (bind(), bind());
        let handles = [(); 2].map(|()| renderer.upload_asset(&asset).unwrap());
        let mut before = Vec::new();
        for bend in [0.0, 0.6, -0.9] {
            assert!(by_card
                .show(&mut renderer, handles[0], world(bend, 0.0))
                .unwrap());
            assert!(by_processor.deform(world(bend, 0.0)));
            renderer
                .update_mesh_vertices(handles[1], by_processor.vertices())
                .unwrap();
            let (card, processor) = (
                draw(&mut renderer, handles[0]),
                draw(&mut renderer, handles[1]),
            );
            let apart = card
                .0
                .iter()
                .zip(&processor.0)
                .filter(|(a, b)| a.abs_diff(**b) > 3);
            assert!(apart.count() < 60, "{bend}");
            assert_ne!(card.0, before, "{bend}");
            before = card.0;
        }
        // Nothing moved; then it is out of sight, and there again.
        assert!(!by_card
            .show(&mut renderer, handles[0], world(-0.9, 0.0))
            .unwrap());
        assert!(by_card
            .show(&mut renderer, handles[0], world(0.0, 500.0))
            .unwrap());
        assert_eq!(draw(&mut renderer, handles[0]).1, 0);
        assert!(by_card
            .show(&mut renderer, handles[0], world(0.0, 0.0))
            .unwrap());
        assert_eq!(draw(&mut renderer, handles[0]).1, 1);
        // Another of its kind takes the mesh the card has, and bends alone.
        let mut other = bind();
        assert_eq!(other.deformer.id(), by_card.deformer.id());
        let base = renderer.upload_asset(&asset).unwrap();
        let alike = renderer.create_dressed_mesh(base, base).unwrap();
        assert!(other.show(&mut renderer, alike, world(-0.9, 0.0)).unwrap());
        assert_eq!(draw(&mut renderer, alike).0, before);
        assert_ne!(draw(&mut renderer, handles[0]).0, before);
        assert_ne!(draw(&mut renderer, base).0, before);
        // Another renderer has nothing of it yet.
        by_card.reset();
        let handle = renderer.upload_asset(&asset).unwrap();
        assert!(by_card
            .show(&mut renderer, handle, world(0.0, 0.0))
            .unwrap());
        assert!(renderer.pose_mesh(handles[1], &[Mat4::IDENTITY]).is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
