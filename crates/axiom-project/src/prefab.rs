//! Prefabs: an object with its children and components saved as a
//! `.aprefab` file, placed in scenes as linked instances (Unity's prefabs).
//! An instance keeps its own name, parent and root transform; everything
//! else comes from the file. Applying an instance writes the file and
//! updates the other instances; reverting replaces an instance from it.
use crate::clipboard::{ObjectClip, PasteTarget};
use crate::Project;
use axiom_core::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

pub const PREFAB_VERSION: u32 = 1;
pub const PREFAB_EXTENSION: &str = "aprefab";
const MAX_PREFAB_BYTES: u64 = crate::MAX_BYTES;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Prefab {
    pub version: u32,
    /// The root object first; its transform is the default placement.
    pub clip: ObjectClip,
}

/// A relative `.aprefab` path inside the asset root.
pub fn check_prefab_path(path: &str) -> Result<&Path> {
    let relative = Path::new(path);
    if path.is_empty()
        || path.len() > 256
        || path.contains(['\\', ':', '\0'])
        || relative
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
        || relative.extension().and_then(|ext| ext.to_str()) != Some(PREFAB_EXTENSION)
    {
        return Err(Error("expected a relative .aprefab path".into()));
    }
    Ok(relative)
}

impl Prefab {
    pub(crate) fn file(root: &Path, path: &str) -> Result<PathBuf> {
        let relative = check_prefab_path(path)?;
        let root = root
            .canonicalize()
            .map_err(|error| Error(error.to_string()))?;
        let file = root.join(relative);
        if let Ok(canonical) = file.canonicalize() {
            if !canonical.starts_with(&root) {
                return Err(Error("prefab must be inside the asset root".into()));
            }
        }
        Ok(file)
    }

    pub fn from_json(bytes: &[u8]) -> Result<Self> {
        if bytes.len() as u64 > MAX_PREFAB_BYTES {
            return Err(Error("prefab exceeds byte limit".into()));
        }
        let prefab: Self = serde_json::from_slice(bytes)
            .map_err(|error| Error(format!("invalid prefab: {error}")))?;
        if prefab.version != PREFAB_VERSION
            || prefab
                .clip
                .objects
                .first()
                .is_none_or(|root| root.parent.is_some())
            || prefab.clip.objects[1..]
                .iter()
                .any(|object| object.parent.is_none())
        {
            return Err(Error("a prefab needs exactly one root object".into()));
        }
        Ok(prefab)
    }

    pub fn load(root: &Path, path: &str) -> Result<Self> {
        let file = Self::file(root, path)?;
        let mut bytes = Vec::new();
        std::fs::File::open(&file)
            .map_err(|_| Error(format!("prefab {path} not found")))?
            .take(MAX_PREFAB_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| Error(error.to_string()))?;
        let mut prefab = Self::from_json(&bytes)?;
        let interfaces = prefab.clip.objects.iter_mut();
        for ui in interfaces.filter_map(|object| object.ui.as_mut()) {
            axiom_game::ui_text::renew(root, ui);
        }
        Ok(prefab)
    }

    /// Write the file (through a temporary file, so a failure leaves the
    /// old one intact).
    pub fn save(&self, root: &Path, path: &str) -> Result<()> {
        let file = Self::file(root, path)?;
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent).map_err(|error| Error(error.to_string()))?;
        }
        let text = serde_json::to_vec_pretty(self).map_err(|error| Error(error.to_string()))?;
        let temporary = file.with_extension("aprefab.tmp");
        std::fs::write(&temporary, text).map_err(|error| Error(error.to_string()))?;
        std::fs::rename(&temporary, &file).map_err(|error| {
            let _ = std::fs::remove_file(&temporary);
            Error(error.to_string())
        })
    }

    /// The structure and components, without the instance's own root name,
    /// placement and ids: equal values mean an unmodified instance.
    fn content(&self) -> serde_json::Value {
        let keys: BTreeMap<u32, usize> = self
            .clip
            .objects
            .iter()
            .enumerate()
            .map(|(index, object)| (object.key, index))
            .collect();
        let objects: Vec<serde_json::Value> = self
            .clip
            .objects
            .iter()
            .enumerate()
            .map(|(index, object)| {
                let mut value = serde_json::to_value(object).unwrap_or_default();
                if let Some(map) = value.as_object_mut() {
                    for key in ["key", "source_parent", "world"] {
                        map.remove(key);
                    }
                    map.insert(
                        "parent".into(),
                        serde_json::json!(object.parent.and_then(|key| keys.get(&key))),
                    );
                    if index == 0 {
                        for key in ["name", "transform", "prefab"] {
                            map.remove(key);
                        }
                    }
                }
                value
            })
            .collect();
        serde_json::json!({ "objects": objects, "materials": self.clip.materials })
    }
}

impl Project {
    /// The prefab instance an object belongs to (itself or an ancestor).
    pub fn prefab_instance(&self, id: u32) -> Option<(u32, &str)> {
        let mut current = Some(id);
        let mut steps = 0;
        while let Some(node) = current {
            if let Some(path) = self.prefabs.get(&node) {
                return Some((node, path));
            }
            steps += 1;
            if steps > self.scene.nodes.len() {
                return None;
            }
            current = self
                .scene
                .nodes
                .iter()
                .find(|candidate| candidate.id == node)
                .and_then(|node| node.parent);
        }
        None
    }

    /// An object and its children as a prefab (the root at the origin of
    /// its own parent space).
    pub fn export_prefab(&self, root: u32) -> Result<Prefab> {
        let mut clip = self.export_objects(&[root])?;
        if let Some(object) = clip.objects.first_mut() {
            object.source_parent = None;
            object.world = None;
            object.prefab = None;
        }
        Ok(Prefab {
            version: PREFAB_VERSION,
            clip,
        })
    }

    /// Whether an instance differs from its prefab (besides its own name
    /// and root placement).
    pub fn prefab_modified(&self, root: u32, prefab: &Prefab) -> Result<bool> {
        Ok(self.export_prefab(root)?.content() != prefab.content())
    }

    /// Link `root` to the prefab at `path` (after saving it).
    pub fn stage_link_prefab(&self, root: u32, path: &str) -> Result<Project> {
        check_prefab_path(path)?;
        if !self.scene.nodes.iter().any(|node| node.id == root) {
            return Err(Error("unknown prefab object".into()));
        }
        let mut candidate = self.clone();
        // A prefab inside the new one is kept as data of the file.
        candidate.prefabs.insert(root, path.to_owned());
        Ok(candidate)
    }

    /// Place an instance under `parent` (None: scene root), optionally on a
    /// ground point (the root keeps its authored height); returns the root.
    pub fn stage_instantiate(
        &self,
        prefab: &Prefab,
        path: &str,
        parent: Option<u32>,
        at: Option<[f32; 3]>,
    ) -> Result<(Project, u32)> {
        check_prefab_path(path)?;
        let (mut candidate, roots) = self.stage_paste(&prefab.clip, PasteTarget::Under(None))?;
        let root = *roots.first().ok_or_else(|| Error("empty prefab".into()))?;
        if let Some(at) = at {
            if let Some(node) = candidate
                .scene
                .nodes
                .iter_mut()
                .find(|node| node.id == root)
            {
                // `at` is a ground point: the root keeps its authored height
                // above it (an orb at y = 0.6 does not sink into the floor).
                let height = node.transform.translation[1];
                node.transform.translation = [at[0], at[1] + height, at[2]];
            }
        }
        if let Some(parent) = parent {
            let mut scene = axiom_scene::Scene::new(candidate.scene.clone())?;
            scene.reparent_preserving_world(root, Some(parent))?;
            candidate.scene = scene.document().clone();
        }
        candidate.prefabs.insert(root, path.to_owned());
        candidate.validated_scene()?;
        Ok((candidate, root))
    }

    /// Replace an instance's content from its prefab, keeping the root's
    /// id, name, parent, transform and place in the hierarchy.
    pub fn stage_revert_instance(&self, root: u32, prefab: &Prefab) -> Result<Project> {
        let path = self
            .prefabs
            .get(&root)
            .cloned()
            .ok_or_else(|| Error("the object is not a prefab instance".into()))?;
        let index = self
            .scene
            .nodes
            .iter()
            .position(|node| node.id == root)
            .ok_or_else(|| Error("unknown prefab object".into()))?;
        let original = self.scene.nodes[index].clone();
        let main = self.cameras.main;
        let (deleted, _) = self.stage_delete(root)?;
        let (mut candidate, roots) = deleted.stage_paste(&prefab.clip, PasteTarget::Under(None))?;
        let pasted = *roots.first().ok_or_else(|| Error("empty prefab".into()))?;
        candidate.renumber(pasted, root)?;
        // The new subtree (appended at the end) goes back to the old place.
        let first = candidate
            .scene
            .nodes
            .iter()
            .position(|node| node.id == root)
            .ok_or_else(|| Error("lost prefab root".into()))?;
        let block: Vec<_> = candidate.scene.nodes.drain(first..).collect();
        let at = index.min(candidate.scene.nodes.len());
        candidate.scene.nodes.splice(at..at, block);
        if let Some(node) = candidate
            .scene
            .nodes
            .iter_mut()
            .find(|node| node.id == root)
        {
            node.name = original.name;
            node.parent = original.parent;
            node.transform = original.transform;
        }
        if main == Some(root) && candidate.cameras.components.contains_key(&root) {
            candidate.cameras.main = Some(root);
        }
        candidate.prefabs.insert(root, path);
        candidate.validated_scene()?;
        Ok(candidate)
    }

    /// Every instance of `path` replaced from `prefab`.
    pub fn stage_update_instances(&self, path: &str, prefab: &Prefab) -> Result<Project> {
        let roots: Vec<u32> = self
            .prefabs
            .iter()
            .filter(|(_, linked)| linked.as_str() == path)
            .map(|(root, _)| *root)
            .collect();
        let mut candidate = self.clone();
        for root in roots {
            if candidate.scene.nodes.iter().any(|node| node.id == root) {
                candidate = candidate.stage_revert_instance(root, prefab)?;
            }
        }
        Ok(candidate)
    }

    /// Give a freshly pasted object `from` the id `to` (which must be free):
    /// only the data a paste creates refers to it.
    fn renumber(&mut self, from: u32, to: u32) -> Result<()> {
        if self.scene.nodes.iter().any(|node| node.id == to) {
            return Err(Error("prefab root id is in use".into()));
        }
        for node in &mut self.scene.nodes {
            if node.id == from {
                node.id = to;
            }
            if node.parent == Some(from) {
                node.parent = Some(to);
            }
        }
        fn rekey<T>(map: &mut BTreeMap<u32, T>, from: u32, to: u32) {
            if let Some(value) = map.remove(&from) {
                map.insert(to, value);
            }
        }
        if self.empty_nodes.remove(&from) {
            self.empty_nodes.insert(to);
        }
        rekey(&mut self.cameras.components, from, to);
        if self.cameras.main == Some(from) {
            self.cameras.main = Some(to);
        }
        rekey(&mut self.lights.components, from, to);
        rekey(&mut self.audio.components, from, to);
        rekey(&mut self.audio_effects.components, from, to);
        rekey(&mut self.particles.components, from, to);
        self.effects = self
            .effects
            .rekey(|id| Some(if id == from { to } else { id }));
        self.events = self
            .events
            .rekey(|id| Some(if id == from { to } else { id }));
        self.players = self
            .players
            .rekey(|id| Some(if id == from { to } else { id }));
        self.ui = self.ui.rekey(|id| Some(if id == from { to } else { id }));
        self.meshes = self
            .meshes
            .rekey(|id| Some(if id == from { to } else { id }));
        self.navigation = self
            .navigation
            .rekey(|id| Some(if id == from { to } else { id }));
        self.constraints = self
            .constraints
            .rekey(|id| Some(if id == from { to } else { id }));
        self.physics = self
            .physics
            .rekey(|id| Some(if id == from { to } else { id }));
        rekey(&mut self.animators.components, from, to);
        rekey(&mut self.animators.legacy, from, to);
        rekey(&mut self.scripts, from, to);
        for component in self.scripts.values_mut().flatten() {
            component.remap_objects(&|id| (id == from).then_some(to));
        }
        for extra in self.extras.values_mut() {
            if extra.owner == from {
                extra.owner = to;
            }
        }
        rekey(&mut self.surfaces.assignments, from, to);
        rekey(&mut self.prefabs, from, to);
        rekey(&mut self.tags, from, to);
        if self.inactive.remove(&from) {
            self.inactive.insert(to);
        }
        if let Some(rules) = &mut self.rules {
            for body in &mut rules.bodies {
                if body.node == from {
                    body.node = to;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn validate_prefab_links(&self) -> Result<()> {
        let ids: BTreeSet<u32> = self.scene.nodes.iter().map(|node| node.id).collect();
        for (id, path) in &self.prefabs {
            if !ids.contains(id) {
                return Err(Error("prefab link on an unknown object".into()));
            }
            check_prefab_path(path)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_scene::{Document, Node, Scene, Transform};

    fn node(id: u32, parent: Option<u32>, x: f32) -> Node {
        Node {
            id,
            name: format!("N{id}"),
            parent,
            transform: Transform {
                translation: [x, 0.0, 0.0],
                ..Transform::default()
            },
            asset: None,
        }
    }

    fn project() -> Project {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![
                node(1, None, 2.0),
                node(2, Some(1), 1.0),
                node(3, None, 0.0),
            ],
        })
        .unwrap();
        let mut project = Project::from_scene(&root, &scene, None, None).unwrap();
        project.empty_nodes.extend([1, 2, 3]);
        project
            .lights
            .components
            .insert(2, crate::LightSettings::new(crate::LightKind::Point));
        project
    }

    #[test]
    fn instances_link_update_and_revert() {
        let project = project();
        let prefab = project.export_prefab(1).unwrap();
        let text = serde_json::to_vec(&prefab).unwrap();
        assert_eq!(Prefab::from_json(&text).unwrap(), prefab);
        let linked = project
            .stage_link_prefab(1, "Prefabs/Lamp.aprefab")
            .unwrap();
        assert!(!linked.prefab_modified(1, &prefab).unwrap());
        assert_eq!(linked.prefab_instance(2), Some((1, "Prefabs/Lamp.aprefab")));

        // A second instance under object 3, placed at a point.
        let (placed, copy) = linked
            .stage_instantiate(
                &prefab,
                "Prefabs/Lamp.aprefab",
                Some(3),
                Some([5.0, 0.0, 0.0]),
            )
            .unwrap();
        let copy_node = placed
            .scene
            .nodes
            .iter()
            .find(|node| node.id == copy)
            .unwrap();
        assert_eq!(copy_node.parent, Some(3));
        assert_eq!(placed.prefabs.len(), 2);
        let children = |project: &Project, root: u32| {
            project
                .scene
                .nodes
                .iter()
                .filter(|node| node.parent == Some(root))
                .count()
        };
        assert_eq!(children(&placed, copy), 1);

        // Edit the first instance: rename it (an override) and change the
        // child's light (a modification), then apply it to the copy.
        let mut edited = placed.clone();
        edited.scene.nodes[0].name = "Lamp A".into();
        assert!(!edited.prefab_modified(1, &prefab).unwrap());
        edited.lights.components.get_mut(&2).unwrap().intensity = 50.0;
        assert!(edited.prefab_modified(1, &prefab).unwrap());
        let applied = edited.export_prefab(1).unwrap();
        let updated = edited
            .stage_update_instances("Prefabs/Lamp.aprefab", &applied)
            .unwrap();
        let child = updated
            .scene
            .nodes
            .iter()
            .find(|node| node.parent == Some(copy))
            .unwrap()
            .id;
        assert_eq!(updated.lights.components[&child].intensity, 50.0);
        // The copy keeps its id, place, parent and position.
        let copy_node = updated
            .scene
            .nodes
            .iter()
            .find(|node| node.id == copy)
            .unwrap();
        assert_eq!(copy_node.parent, Some(3));
        assert_eq!(copy_node.transform.translation[0], 5.0 - 0.0 - 0.0 - 0.0);
        assert!(!updated.prefab_modified(copy, &applied).unwrap());
        assert_eq!(updated.scene.nodes[0].name, "Lamp A");
        assert_eq!(updated.scene.nodes[0].id, 1);

        // Revert brings the file's content back.
        let reverted = updated.stage_revert_instance(1, &prefab).unwrap();
        let child = reverted
            .scene
            .nodes
            .iter()
            .find(|node| node.parent == Some(1))
            .unwrap()
            .id;
        assert_eq!(reverted.lights.components[&child].intensity, 8.0);
        assert_eq!(reverted.scene.nodes[0].id, 1);
        assert!(reverted.stage_revert_instance(3, &prefab).is_err());
        for bad in ["../x.aprefab", "a.json", ""] {
            assert!(check_prefab_path(bad).is_err());
        }
    }
}
