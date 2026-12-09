//! External script asset references and portable gameplay conversion.
use super::Project;
use axiom_core::{Error, Result};
use axiom_game::{
    behaviors::{ScriptSource, MAX_SCRIPTS, MAX_SOURCE_BYTES},
    Rules,
};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

fn check_relative(path: &str) -> Result<&Path> {
    let relative = Path::new(path);
    if path.is_empty()
        || path.len() > 256
        || path.contains(['\\', ':', '\0'])
        || relative
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
        || relative.extension().and_then(|ext| ext.to_str()) != Some("rhai")
    {
        return Err(Error("expected a relative .rhai asset path".into()));
    }
    Ok(relative)
}

impl Project {
    pub fn has_legacy_gameplay(&self) -> bool {
        self.rules.as_ref().is_some_and(|rules| rules.version != 4)
    }

    /// Preserve all body definitions; discard legacy player and objective bindings.
    pub fn stage_script_conversion(&self) -> Result<Self> {
        let mut candidate = self.clone();
        if let Some(rules) = &mut candidate.rules {
            if rules.version != 4 {
                *rules = Rules::physics_only(std::mem::take(&mut rules.bodies));
            }
        }
        candidate.validated_scene()?;
        Ok(candidate)
    }

    pub fn stage_script(&self, id: u32, path: Option<String>) -> Result<Self> {
        if !self.scene.nodes.iter().any(|node| node.id == id) {
            return Err(Error("unknown script object".into()));
        }
        let mut candidate = self.clone();
        if let Some(path) = path {
            candidate.scripts.insert(id, path);
        } else {
            candidate.scripts.remove(&id);
        }
        candidate.validated_scene()?;
        Ok(candidate)
    }

    pub(crate) fn validate_script_bindings(&self) -> Result<()> {
        if self.scripts.len() > MAX_SCRIPTS {
            return Err(Error("too many script components".into()));
        }
        if !self.scripts.is_empty() && self.has_legacy_gameplay() {
            return Err(Error(
                "convert legacy Game Rules before attaching scripts".into(),
            ));
        }
        for (&id, path) in &self.scripts {
            check_relative(path)?;
            if self.cameras.components.contains_key(&id)
                || self.scene.nodes.iter().any(|node| node.parent == Some(id))
            {
                return Err(Error(
                    "scripts currently require non-camera leaf nodes".into(),
                ));
            }
            let mut current = Some(id);
            let mut visited = 0;
            while let Some(node_id) = current {
                visited += 1;
                if visited > self.scene.nodes.len() {
                    return Err(Error("invalid script hierarchy".into()));
                }
                let node = self
                    .scene
                    .nodes
                    .iter()
                    .find(|node| node.id == node_id)
                    .ok_or_else(|| Error("unknown script node".into()))?;
                if self
                    .animation
                    .as_ref()
                    .is_some_and(|clip| clip.tracks.iter().any(|track| track.node == node_id))
                {
                    return Err(Error("script transform overlaps animation".into()));
                }
                current = node.parent;
            }
        }
        Ok(())
    }

    pub fn script_asset_path(root: &Path, path: &str) -> Result<PathBuf> {
        let relative = check_relative(path)?;
        let root = root
            .canonicalize()
            .map_err(|error| Error(error.to_string()))?;
        let joined = root.join(relative);
        let canonical = joined
            .canonicalize()
            .map_err(|error| Error(error.to_string()))?;
        if canonical != joined || !canonical.starts_with(&root) || !canonical.is_file() {
            return Err(Error(
                "script must be a regular file inside the asset root".into(),
            ));
        }
        Ok(canonical)
    }

    pub fn read_script(root: &Path, path: &str) -> Result<String> {
        let path = Self::script_asset_path(root, path)?;
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .map_err(|error| Error(error.to_string()))?
            .take(MAX_SOURCE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| Error(error.to_string()))?;
        if bytes.len() > MAX_SOURCE_BYTES {
            return Err(Error("script exceeds source byte limit".into()));
        }
        String::from_utf8(bytes).map_err(|error| Error(error.to_string()))
    }

    pub fn load_script_sources(&self, root: &Path) -> Result<Vec<ScriptSource>> {
        self.validate_script_bindings()?;
        self.scripts
            .iter()
            .map(|(&node, path)| {
                Ok(ScriptSource {
                    node,
                    path: path.clone(),
                    source: Self::read_script(root, path)?,
                })
            })
            .collect()
    }
}
