//! Animator components (Unity's Animator, simplified) on scene objects.
//! Settings are authored data; clips are `.aanim` files from model import,
//! loaded when a game starts and played by `axiom_game::animators`.
use crate::Project;
use axiom_animation::avatar::{Avatar, AVATAR_FILE};
use axiom_animation::controller::Controller;
use axiom_animation::model::ModelClip;
use axiom_assets::cache::SharedFiles;
use axiom_core::{Error, Result};
pub use axiom_game::animators::{AnimatorSettings, MAX_ANIMATORS};
use axiom_game::limits::of_the_scene;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, LazyLock};

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Animators {
    pub components: BTreeMap<u32, AnimatorSettings>,
    /// Legacy Animation components (Unity's Animation): the same clip
    /// player with a wrap mode, kept apart from Animators.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub legacy: BTreeMap<u32, AnimatorSettings>,
}

impl Animators {
    pub fn is_empty(&self) -> bool {
        self.components.is_empty() && self.legacy.is_empty()
    }

    /// Animators and Animations together: of an object with both, the
    /// Animator.
    pub fn players(&self) -> BTreeMap<u32, AnimatorSettings> {
        let mut out = self.legacy.clone();
        out.extend(
            self.components
                .iter()
                .map(|(id, settings)| (*id, settings.clone())),
        );
        out
    }

    pub(crate) fn validate(&self, project: &Project) -> Result<()> {
        for (title, all) in [
            ("Animators", &self.components),
            ("Animations", &self.legacy),
        ] {
            axiom_game::limits::check(title, MAX_ANIMATORS, of_the_scene(all.keys()))?;
        }
        let nodes = project.nodes_by_id();
        for (id, settings) in self.components.iter().chain(&self.legacy) {
            if !nodes.contains_key(id) {
                return Err(Error("Animator on an unknown object".into()));
            }
            settings.validate()?;
        }
        Ok(())
    }

    /// Every clip file named by a component.
    pub fn clip_paths(&self) -> impl Iterator<Item = &str> {
        self.components
            .values()
            .chain(self.legacy.values())
            .flat_map(|settings| settings.clips.iter().map(String::as_str))
    }

    /// Every controller named by a component.
    pub fn controller_paths(&self) -> impl Iterator<Item = &str> {
        let players = self.components.values().chain(self.legacy.values());
        players.filter_map(|settings| settings.controller.as_deref())
    }

    /// The Animators with the controllers they name, read, and with the bones
    /// of their meshes where nothing else tells which carry the body.
    pub(crate) fn ready(
        &self,
        root: &Path,
        project: &Project,
        held: &[Arc<axiom_assets::Asset>],
    ) -> Result<BTreeMap<u32, AnimatorSettings>> {
        let mut components = self.with_graphs(root)?;
        let wants = |settings: &AnimatorSettings| {
            // An avatar tells it, unless it has no hips.
            let hips = |path: &String| {
                load_avatar(root, path).is_ok_and(|avatar| avatar.parts.contains_key("hips"))
            };
            settings.root_motion
                && settings.root_bone.is_none()
                && !settings.avatar.as_ref().is_some_and(hips)
        };
        if !components.values().any(wants) {
            return Ok(components);
        }
        let parents: BTreeMap<u32, Option<u32>> = {
            let nodes = project.scene.nodes.iter();
            nodes.map(|node| (node.id, node.parent)).collect()
        };
        let skins: BTreeMap<&str, &str> = {
            let assets = project.visual.materials.keys().zip(held);
            assets
                .filter_map(|(path, asset)| Some((path.as_str(), asset.material.skin.as_deref()?)))
                .collect()
        };
        let mut bones: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for node in &project.scene.nodes {
            let Some(skin) = node.asset.as_deref().and_then(|asset| skins.get(asset)) else {
                continue;
            };
            let above =
                std::iter::successors(Some(node.id), |id| parents.get(id).copied().flatten());
            let Some(animator) = above.take(256).find(|id| components.contains_key(id)) else {
                continue;
            };
            let settings = components.get_mut(&animator).expect("found above");
            if !wants(settings) {
                continue;
            }
            if !bones.contains_key(skin) {
                // What is wrong with it is told by those that draw it.
                let read = axiom_assets::resolve_file(root, Path::new(skin))
                    .and_then(|file| axiom_animation::model::ModelSkin::load(&file));
                bones.insert(skin, read.map_or(Vec::new(), |skin| skin.weighted()));
            }
            settings.weighted.extend(bones[skin].iter().cloned());
        }
        Ok(components)
    }

    /// The Animators with the controllers they name, read.
    pub(crate) fn with_graphs(&self, root: &Path) -> Result<BTreeMap<u32, AnimatorSettings>> {
        let mut components = self.components.clone();
        for settings in components.values_mut() {
            if let Some(path) = &settings.controller {
                settings.graph = Some(load_controller(root, path)?);
            }
        }
        Ok(components)
    }

    /// Every avatar named by a component.
    pub fn avatar_paths(&self) -> impl Iterator<Item = &str> {
        let players = self.components.values().chain(self.legacy.values());
        players.filter_map(|settings| settings.avatar.as_deref())
    }
}

/// The avatar in the folder of a clip, by its path in the asset root.
pub fn clip_avatar(root: &Path, clip: &str) -> Option<String> {
    let file = root.join(clip);
    ModelClip::avatar_file(&file)?;
    let folder = clip.rsplit_once('/').map(|(folder, _)| folder);
    Some(folder.map_or_else(
        || AVATAR_FILE.to_owned(),
        |folder| format!("{folder}/{AVATAR_FILE}"),
    ))
}

/// Load an avatar under the asset root; it is parsed once while somebody
/// has it.
pub fn load_avatar(root: &Path, path: &str) -> Result<Arc<Avatar>> {
    static SHARED: LazyLock<SharedFiles<Avatar>> = LazyLock::new(Default::default);
    let told = |error: Error| Error(format!("avatar {path}: {}", error.0));
    let file = axiom_assets::resolve_file(root, Path::new(path)).map_err(told)?;
    SHARED.get(&file, || {
        Ok((Avatar::load(&file).map_err(told)?, Vec::new()))
    })
}

/// Load an animator controller under the asset root; it is parsed once while
/// somebody has it.
pub fn load_controller(root: &Path, path: &str) -> Result<Arc<Controller>> {
    static SHARED: LazyLock<SharedFiles<Controller>> = LazyLock::new(Default::default);
    let told = |error: Error| Error(format!("animator controller {path}: {}", error.0));
    let file = axiom_assets::resolve_file(root, Path::new(path)).map_err(told)?;
    SHARED.get(&file, || {
        Ok((Controller::load(&file).map_err(told)?, Vec::new()))
    })
}

/// Load one clip file under the asset root.
/// It is parsed once while somebody has it.
pub fn load_clip(root: &Path, path: &str) -> Result<Arc<ModelClip>> {
    static SHARED: LazyLock<SharedFiles<ModelClip>> = LazyLock::new(Default::default);
    let file = axiom_assets::resolve_file(root, Path::new(path))
        .map_err(|error| Error(format!("animation clip {path}: {}", error.0)))?;
    SHARED.get(&file, || {
        let clip = ModelClip::load(&file)
            .map_err(|error| Error(format!("animation clip {path}: {}", error.0)))?;
        Ok((clip, ModelClip::avatar_file(&file).into_iter().collect()))
    })
}

impl Project {
    /// A copy with a legacy Animation added, replaced (Some) or removed.
    pub fn stage_animation(&self, id: u32, settings: Option<AnimatorSettings>) -> Result<Project> {
        if !self.scene.nodes.iter().any(|node| node.id == id) {
            return Err(Error("unknown Animation object".into()));
        }
        let mut candidate = self.clone();
        match settings {
            Some(settings) => {
                settings.validate()?;
                candidate.animators.legacy.insert(id, settings);
            }
            None => {
                candidate
                    .animators
                    .legacy
                    .remove(&id)
                    .ok_or_else(|| Error("the object has no Animation".into()))?;
            }
        }
        candidate.animators.validate(&candidate)?;
        Ok(candidate)
    }

    /// A copy with an Animator added, replaced (Some) or removed (None).
    pub fn stage_animator(&self, id: u32, settings: Option<AnimatorSettings>) -> Result<Project> {
        if !self.scene.nodes.iter().any(|node| node.id == id) {
            return Err(Error("unknown Animator object".into()));
        }
        let mut candidate = self.clone();
        match settings {
            Some(settings) => {
                settings.validate()?;
                candidate.animators.components.insert(id, settings);
            }
            None => {
                candidate
                    .animators
                    .components
                    .remove(&id)
                    .ok_or_else(|| Error("the object has no Animator".into()))?;
            }
        }
        candidate.animators.validate(&candidate)?;
        Ok(candidate)
    }

    /// Load every clip the Animators name (synchronous file I/O; not a
    /// frame-loop operation).
    pub fn load_animation_clips(&self, root: &Path) -> Result<BTreeMap<String, Arc<ModelClip>>> {
        let mut clips = BTreeMap::new();
        for path in self.animators.clip_paths() {
            if !clips.contains_key(path) {
                clips.insert(path.to_owned(), load_clip(root, path)?);
            }
        }
        let bytes: usize = clips.values().map(|clip| clip.payload_bytes()).sum();
        let most = axiom_game::animators::MAX_CLIP_BYTES;
        if bytes > most {
            return Err(Error(format!(
                "the animation clips of the scene take {} MiB of at most {}; use shorter clips or fewer of them",
                bytes.div_ceil(1 << 20),
                most >> 20
            )));
        }
        Ok(clips)
    }

    /// Load every avatar the Animators name.
    pub fn load_avatars(&self, root: &Path) -> Result<BTreeMap<String, Arc<Avatar>>> {
        let mut avatars = BTreeMap::new();
        for path in self.animators.avatar_paths() {
            if !avatars.contains_key(path) {
                avatars.insert(path.to_owned(), load_avatar(root, path)?);
            }
        }
        Ok(avatars)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_scene::{Document, Node, Scene, Transform};

    #[test]
    fn animators_stage_validate_copy_and_delete() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let node = |id, parent| Node {
            id,
            name: format!("N{id}"),
            parent,
            transform: Transform::default(),
            asset: None,
        };
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![node(1, None), node(2, Some(1))],
        })
        .unwrap();
        let project = Project::from_scene(&root, &scene, None, None).unwrap();
        let settings = AnimatorSettings {
            clips: vec!["Hero/anim-0.aanim".into()],
            speed: 1.5,
            ..AnimatorSettings::default()
        };
        let staged = project.stage_animator(1, Some(settings.clone())).unwrap();
        assert_eq!(staged.animators.components[&1], settings);
        let text = serde_json::to_string(&staged).unwrap();
        assert!(text.contains("animators"));
        let loaded: Project = serde_json::from_str(&text).unwrap();
        assert_eq!(loaded.animators, staged.animators);
        assert!(project.stage_animator(9, Some(settings.clone())).is_err());
        assert!(project.stage_animator(1, None).is_err());
        let mut bad = settings.clone();
        bad.clips = vec!["C:/x.aanim".into()];
        assert!(project.stage_animator(1, Some(bad)).is_err());
        // The clip file does not exist under the root.
        assert!(staged.load_animation_clips(&root).is_err());
        // Copies and prefabs carry the Animator; deleting drops it.
        let clip = staged.export_objects(&[1]).unwrap();
        let (pasted, ids) = staged
            .stage_paste(&clip, crate::PasteTarget::Beside)
            .unwrap();
        assert_eq!(pasted.animators.components[&ids[0]], settings);
        let (deleted, _) = staged.stage_delete(1).unwrap();
        assert!(deleted.animators.is_empty());
        assert!(staged.stage_animator(1, None).unwrap().animators.is_empty());
    }
}
