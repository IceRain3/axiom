//! Files a scene names that are gone or broken: the editor opens the scene
//! all the same and says which, and a game begins without what they are for.
//! What the scene says of them stays in it, and works again once they are
//! back.
use crate::animators::AnimatorSettings;
use crate::Project;
use axiom_assets::AssetStore;
use axiom_core::{Error, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// A file of the scene that cannot be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lost {
    pub path: String,
    /// What names it and what is wrong.
    pub error: String,
}

impl Project {
    /// What [`Project::validate_assets`] would complain about, file by file.
    pub fn lost_files(&self, root: &Path) -> Vec<Lost> {
        let mut lost = Vec::new();
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        let mut look = |path, check: &mut dyn FnMut() -> Result<()>| {
            if seen.insert(path) {
                if let Err(Error(error)) = check() {
                    let error = match error.contains(path) {
                        true => error,
                        false => format!("{path}: {error}"),
                    };
                    let path = path.to_owned();
                    lost.push(Lost { path, error });
                }
            }
        };
        for (&node, list) in &self.scripts {
            for component in list {
                look(&component.path, &mut || {
                    let read = Self::read_script(root, &component.path).and_then(|source| {
                        Self::read_libraries(root, &component.path, &source).map(drop)
                    });
                    let told =
                        |error: Error| Error(format!("{}: {}", self.whereabouts(node), error.0));
                    read.map_err(told)
                });
                let data = component.fields.values().filter_map(|value| value.as_str());
                for path in data.filter(|path| path.ends_with(".adata")) {
                    look(path, &mut || Self::data_values(root, path).map(drop));
                }
            }
        }
        let mut store = AssetStore::default();
        for path in self.visual.materials.keys() {
            look(path, &mut || store.load(root, Path::new(path)).map(drop));
        }
        for (name, material) in &self.surfaces.materials {
            look(name, &mut || {
                material.load_textures(root)?;
                axiom_render::shader::surface_shader(root, material).map(drop)
            });
        }
        for path in self.audio.clips() {
            look(path, &mut || Self::audio_asset_path(root, path).map(drop));
        }
        for path in self.animators.clip_paths() {
            look(path, &mut || {
                crate::animators::load_clip(root, path).map(drop)
            });
        }
        for path in self.animators.avatar_paths() {
            look(path, &mut || {
                crate::animators::load_avatar(root, path).map(drop)
            });
        }
        for path in self.animators.controller_paths() {
            look(path, &mut || {
                crate::animators::load_controller(root, path).map(drop)
            });
        }
        lost
    }

    /// [`Project::validate_assets`] that lets files be lost when `known`
    /// allows it; everything else has to be in order.
    pub fn validate_but(
        &self,
        root: &Path,
        known: impl FnOnce() -> Vec<Lost>,
    ) -> Result<BTreeMap<String, bool>> {
        let error = match self.validate_assets(root) {
            Ok(assets) => return Ok(assets),
            Err(error) => error,
        };
        self.validated_scene()?;
        let lost = self.lost_files(root);
        if lost.is_empty() {
            return Err(error);
        }
        let known: BTreeSet<String> = known().into_iter().map(|own| own.path).collect();
        if let Some(new) = lost.into_iter().find(|own| !known.contains(&own.path)) {
            return Err(Error(new.error));
        }
        // What the lost ones had is as the scene says.
        let mut store = AssetStore::default();
        let paths = self.visual.materials.keys();
        let assets = paths.map(|path| {
            let asset = store.load(root, Path::new(path));
            let asset = asset.and_then(|id| store.get(id));
            let normal = asset.map_or(true, |asset| asset.normal_texture.is_some());
            (path.clone(), normal)
        });
        let assets = assets.collect();
        self.visual.validate(&assets)?;
        Ok(assets)
    }

    /// Whether a file the scene names itself is not there: quick to see.
    pub(crate) fn lacks_files(&self, root: &Path) -> bool {
        let scripts = self.scripts.values().flatten();
        let scripts = scripts.map(|component| component.path.as_str());
        let models = self.visual.materials.keys().map(String::as_str);
        let builtin = |path: &&str| !path.starts_with("__axiom_builtin__");
        let animators = &self.animators;
        let mut named = (scripts.chain(models.filter(builtin)))
            .chain(self.audio.clips())
            .chain(animators.clip_paths())
            .chain(animators.avatar_paths())
            .chain(animators.controller_paths());
        let pictures = self.surfaces.materials.values();
        let mut pictures = pictures.flat_map(|material| material.dependencies());
        named.any(|path| !root.join(path).is_file())
            || pictures.any(|path| !root.join(path).is_file())
    }

    /// The scene without what it cannot have: scripts, sounds and clips that
    /// are gone are left out, objects whose mesh is gone do not show, and
    /// what lost its material looks as its mesh does.
    pub fn without_lost(&self, lost: &[Lost]) -> Result<Self> {
        let gone: BTreeSet<&str> = lost.iter().map(|own| own.path.as_str()).collect();
        let is_gone = |path: &str| gone.contains(path);
        let mut out = self.clone();
        for list in out.scripts.values_mut() {
            list.retain(|component| {
                let mut data = component.fields.values().filter_map(|value| value.as_str());
                !is_gone(&component.path) && !data.any(is_gone)
            });
        }
        out.scripts.retain(|_, list| !list.is_empty());
        let mut bare = BTreeSet::new();
        for node in &mut out.scene.nodes {
            if node.asset.as_deref().is_some_and(is_gone) {
                node.asset = None;
                bare.insert(node.id);
            }
        }
        out.visual.materials.retain(|path, _| !is_gone(path));
        out.surfaces
            .assignments
            .retain(|node, name| !is_gone(name) && !bare.contains(node));
        out.surfaces.materials.retain(|name, _| !is_gone(name));
        out.empty_nodes.extend(&bare);
        for settings in
            (out.animators.components.values_mut()).chain(out.animators.legacy.values_mut())
        {
            leave_out(settings, is_gone);
        }
        for source in out.audio.components.values_mut() {
            source.clip = source.clip.take().filter(|clip| !is_gone(clip));
        }
        out.validated_scene()?;
        Ok(out)
    }
}

/// Take clips from an Animator; the others stay what they are for.
fn leave_out(settings: &mut AnimatorSettings, is_gone: impl Fn(&str) -> bool) {
    let mut left = 0;
    let places: Vec<Option<usize>> = (settings.clips.iter())
        .map(|clip| {
            let stays = !is_gone(clip);
            left += usize::from(stays);
            stays.then(|| left - 1)
        })
        .collect();
    let place = |clip: usize| places.get(clip).copied().flatten();
    match place(settings.clip) {
        Some(clip) => settings.clip = clip,
        // Another one instead of it would be a surprise.
        None if settings.clip < places.len() => {
            (settings.clip, settings.play_on_start) = (0, false);
        }
        None => {}
    }
    for layer in &mut settings.layers {
        layer.clip = layer.clip.and_then(place);
    }
    settings.clips.retain(|clip| !is_gone(clip));
    settings.avatar = settings.avatar.take().filter(|path| !is_gone(path));
    settings.controller = settings.controller.take().filter(|path| !is_gone(path));
}
