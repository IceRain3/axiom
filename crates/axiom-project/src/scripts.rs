//! External script asset references and portable gameplay conversion.
use super::Project;
use axiom_core::{Error, Result};
use axiom_game::{
    behaviors::{ScriptSource, MAX_SCRIPTS, MAX_SCRIPTS_PER_OBJECT, MAX_SOURCE_BYTES},
    Rules,
};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::Read;

/// A script component on an object (an object may hold several, like
/// MonoBehaviours): the script file, whether it is enabled and the values
/// of its public fields on this object. Object references in fields are
/// `{"id": n}` so copies and prefabs can remap them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScriptComponent {
    pub path: String,
    #[serde(default = "enabled", skip_serializing_if = "is_enabled")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub fields: serde_json::Map<String, Value>,
}

fn enabled() -> bool {
    true
}

fn is_enabled(value: &bool) -> bool {
    *value
}

impl ScriptComponent {
    pub fn new(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            enabled: true,
            fields: Default::default(),
        }
    }

    /// Point object references (`{"id": n}`) elsewhere: `map` gives the
    /// new id, or None to keep the reference.
    pub fn remap_objects(&mut self, map: &dyn Fn(u32) -> Option<u32>) {
        for value in self.fields.values_mut() {
            if let Some(id) = object_ref(value) {
                if let Some(new) = map(id) {
                    *value = serde_json::json!({ "id": new });
                }
            }
        }
    }
}

/// The object id of a field value `{"id": n}`.
pub fn object_ref(value: &Value) -> Option<u32> {
    let map = value.as_object()?;
    if map.len() != 1 {
        return None;
    }
    map.get("id")?
        .as_u64()
        .and_then(|id| u32::try_from(id).ok())
}

/// Scenes saved before multiple scripts stored one path per object.
pub(crate) fn deserialize_scripts<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<BTreeMap<u32, Vec<ScriptComponent>>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Stored {
        One(String),
        Many(Vec<ScriptComponent>),
    }
    let stored = BTreeMap::<u32, Stored>::deserialize(deserializer)?;
    Ok(stored
        .into_iter()
        .map(|(id, stored)| {
            let list = match stored {
                Stored::One(path) => vec![ScriptComponent::new(path)],
                Stored::Many(list) => list,
            };
            (id, list)
        })
        .filter(|(_, list)| !list.is_empty())
        .collect())
}

/// A stored field value: a number, true/false, text, up to four numbers, an
/// object reference or null.
fn field_value_ok(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(_) => true,
        Value::Number(number) => number.as_f64().is_some_and(f64::is_finite),
        Value::String(text) => text.chars().count() <= 1024,
        Value::Array(items) => {
            items.len() <= 4
                && items
                    .iter()
                    .all(|item| item.as_f64().is_some_and(f64::is_finite))
        }
        Value::Object(_) => object_ref(value).is_some(),
    }
}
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

    /// Set the object's first script (keeping its other scripts) or, with
    /// None, remove all its scripts.
    pub fn stage_script(&self, id: u32, path: Option<String>) -> Result<Self> {
        if !self.scene.nodes.iter().any(|node| node.id == id) {
            return Err(Error("unknown script object".into()));
        }
        let mut candidate = self.clone();
        match path {
            Some(path) => {
                let list = candidate.scripts.entry(id).or_default();
                match list.first_mut() {
                    Some(first) if first.path != path => *first = ScriptComponent::new(path),
                    Some(_) => {}
                    None => list.push(ScriptComponent::new(path)),
                }
            }
            None => {
                candidate.scripts.remove(&id);
            }
        }
        candidate.validated_scene()?;
        Ok(candidate)
    }

    /// Add a script component at the end of the object's scripts (one
    /// script may be added several times, like a MonoBehaviour).
    pub fn stage_add_script(&self, id: u32, path: String) -> Result<Self> {
        if !self.scene.nodes.iter().any(|node| node.id == id) {
            return Err(Error("unknown script object".into()));
        }
        let mut candidate = self.clone();
        candidate
            .scripts
            .entry(id)
            .or_default()
            .push(ScriptComponent::new(path));
        candidate.validated_scene()?;
        Ok(candidate)
    }

    /// Replace (Some) or remove (None) the script component in `slot`.
    pub fn stage_script_slot(
        &self,
        id: u32,
        slot: usize,
        component: Option<ScriptComponent>,
    ) -> Result<Self> {
        let mut candidate = self.clone();
        let list = candidate
            .scripts
            .get_mut(&id)
            .filter(|list| slot < list.len())
            .ok_or_else(|| Error(format!("object {id} has no script {slot}")))?;
        match component {
            Some(component) => list[slot] = component,
            None => {
                list.remove(slot);
                if list.is_empty() {
                    candidate.scripts.remove(&id);
                }
            }
        }
        candidate.validated_scene()?;
        Ok(candidate)
    }

    /// Move the script component in `slot` to `to` among the object's
    /// scripts (Unity's Move Up / Move Down).
    pub fn stage_move_script(&self, id: u32, slot: usize, to: usize) -> Result<Self> {
        let mut candidate = self.clone();
        let list = candidate
            .scripts
            .get_mut(&id)
            .filter(|list| slot < list.len() && to < list.len())
            .ok_or_else(|| Error(format!("object {id} has no script {slot} or {to}")))?;
        let component = list.remove(slot);
        list.insert(to, component);
        candidate.validated_scene()?;
        Ok(candidate)
    }

    /// The script components of an object (empty without scripts).
    pub fn scripts_of(&self, id: u32) -> &[ScriptComponent] {
        self.scripts.get(&id).map_or(&[], Vec::as_slice)
    }

    /// Every script path in use, with the object holding it.
    pub fn script_paths(&self) -> impl Iterator<Item = (u32, &str)> {
        self.scripts.iter().flat_map(|(&id, list)| {
            list.iter()
                .map(move |component| (id, component.path.as_str()))
        })
    }

    pub(crate) fn validate_script_bindings(&self) -> Result<()> {
        let of_scene = |(id, list): (&u32, &Vec<ScriptComponent>)| {
            axiom_game::limits::of_the_scene([id]) * list.len()
        };
        let total: usize = self.scripts.iter().map(of_scene).sum();
        axiom_game::limits::check("scripts", MAX_SCRIPTS, total)?;
        for (&id, list) in &self.scripts {
            if list.is_empty() || list.len() > MAX_SCRIPTS_PER_OBJECT {
                return Err(Error(format!(
                    "object {id} holds 1…{MAX_SCRIPTS_PER_OBJECT} script components"
                )));
            }
            for component in list {
                check_relative(&component.path)?;
                if component.fields.len() > axiom_game::script_fields::MAX_FIELDS {
                    return Err(Error("too many script field values".into()));
                }
                for (name, value) in &component.fields {
                    if name.is_empty() || name.len() > 64 || !field_value_ok(value) {
                        return Err(Error(format!(
                            "{}: bad value for field {name}",
                            component.path
                        )));
                    }
                }
            }
        }
        if !self.scripts.is_empty() && self.has_legacy_gameplay() {
            return Err(Error(
                "convert legacy Game Rules before attaching scripts".into(),
            ));
        }
        let nodes = self.nodes_by_id();
        for &id in self.scripts.keys() {
            let mut current = Some(id);
            let mut visited = 0;
            while let Some(node_id) = current {
                visited += 1;
                if visited > self.scene.nodes.len() {
                    return Err(Error("invalid script hierarchy".into()));
                }
                let node = nodes
                    .get(&node_id)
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
            .map_err(|error| Error(format!("the script {path} cannot be read: {error}")))?;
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

    /// The library scripts a script names in `fn uses()`, read from the
    /// asset root: each once, a library's own libraries before it, at most
    /// 16 and 4 levels deep.
    pub fn read_libraries(root: &Path, path: &str, source: &str) -> Result<Vec<(String, String)>> {
        fn visit(
            root: &Path,
            path: &str,
            source: &str,
            depth: usize,
            seen: &mut Vec<String>,
            out: &mut Vec<(String, String)>,
        ) -> Result<()> {
            let uses = axiom_game::behaviors::script_uses(source)
                .map_err(|error| Error(format!("{path}: {error}")))?;
            for library in uses {
                if seen.contains(&library) {
                    continue;
                }
                if depth >= 4 || out.len() >= axiom_game::behaviors::MAX_LIBRARIES {
                    return Err(Error(format!(
                        "{path}: libraries nest at most 4 deep and number at most 16"
                    )));
                }
                seen.push(library.clone());
                let text = Project::read_script(root, &library)
                    .map_err(|error| Error(format!("{path} uses {library}: {}", error.0)))?;
                visit(root, &library, &text, depth + 1, seen, out)?;
                out.push((library, text));
            }
            Ok(())
        }
        let mut out = Vec::new();
        let mut seen = vec![path.to_owned()];
        visit(root, path, source, 0, &mut seen, &mut out)?;
        Ok(out)
    }

    /// An object as errors tell of it: its prefab and its name.
    pub(crate) fn whereabouts(&self, node: u32) -> String {
        let nodes = self.nodes_by_id();
        let name = nodes.get(&node).map_or("", |own| own.name.as_str());
        let mut up = Some(node);
        for _ in 0..=nodes.len() {
            let Some(id) = up else { break };
            if let Some(prefab) = self.prefabs.get(&id) {
                return format!("{prefab}, object {name}");
            }
            up = nodes.get(&id).and_then(|own| own.parent);
        }
        format!("object {name}")
    }

    pub fn load_script_sources(&self, root: &Path) -> Result<Vec<ScriptSource>> {
        self.validate_script_bindings()?;
        let mut sources = Vec::new();
        // Many objects share a script (prefab instances): read it once.
        type Library = (String, String);
        let mut read: BTreeMap<&str, (String, Vec<Library>)> = BTreeMap::new();
        for (&node, list) in &self.scripts {
            for (slot, component) in list.iter().enumerate() {
                // Object references reach scripts as ids.
                let fields = component
                    .fields
                    .iter()
                    .map(|(name, value)| {
                        let value = object_ref(value).map_or_else(|| value.clone(), |id| id.into());
                        (name.clone(), value)
                    })
                    .collect();
                if !read.contains_key(component.path.as_str()) {
                    let source = Self::read_script(root, &component.path);
                    let source = source.map_err(|error| {
                        Error(format!("{}: {}", self.whereabouts(node), error.0))
                    })?;
                    let libraries = Self::read_libraries(root, &component.path, &source)?;
                    read.insert(&component.path, (source, libraries));
                }
                let (source, libraries) = read[component.path.as_str()].clone();
                // Data assets the fields name, read once per load.
                let mut data = BTreeMap::new();
                for value in component.fields.values() {
                    let Some(path) = value.as_str().filter(|path| path.ends_with(".adata")) else {
                        continue;
                    };
                    if !data.contains_key(path) {
                        let (_, _, values) = Self::data_values(root, path)?;
                        data.insert(path.to_owned(), Value::Object(values));
                    }
                }
                sources.push(ScriptSource {
                    node,
                    path: component.path.clone(),
                    source,
                    slot,
                    disabled: !component.enabled,
                    fields,
                    libraries,
                    data,
                });
            }
        }
        Ok(sources)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn old_single_scripts_load_and_components_validate() {
        #[derive(Deserialize)]
        struct Holder {
            #[serde(deserialize_with = "deserialize_scripts")]
            scripts: BTreeMap<u32, Vec<ScriptComponent>>,
        }
        let holder: Holder = serde_json::from_value(json!({"scripts": {
            "2": "Scripts/a.rhai",
            "3": [{"path": "Scripts/a.rhai"}, {"path": "Scripts/b.rhai", "enabled": false,
                   "fields": {"speed": 2.5, "target": {"id": 2}}}],
            "4": []
        }}))
        .unwrap();
        assert_eq!(
            holder.scripts[&2],
            vec![ScriptComponent::new("Scripts/a.rhai")]
        );
        assert_eq!(holder.scripts[&3].len(), 2);
        assert!(!holder.scripts[&3][1].enabled);
        assert!(!holder.scripts.contains_key(&4), "empty lists are dropped");
        // Saved compactly: enabled and empty fields are left out.
        assert_eq!(
            serde_json::to_value(&holder.scripts[&3][0]).unwrap(),
            json!({"path": "Scripts/a.rhai"})
        );
        let mut moved = holder.scripts[&3][1].clone();
        moved.remap_objects(&|id| (id == 2).then_some(9));
        assert_eq!(moved.fields["target"], json!({"id": 9}));
        assert_eq!(object_ref(&json!({"id": 4})), Some(4));
        assert_eq!(object_ref(&json!({"id": 4, "x": 1})), None);
        for (value, ok) in [
            (json!(1.5), true),
            (json!([1, 2, 3, 4]), true),
            (json!([1, 2, 3, 4, 5]), false),
            (json!({"a": 1}), false),
            (json!("x".repeat(2000)), false),
        ] {
            assert_eq!(field_value_ok(&value), ok, "{value}");
        }
    }

    #[test]
    fn libraries_are_read_once_in_dependency_order() {
        let root = std::env::temp_dir().join(format!("axiom-libs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Lib")).unwrap();
        let write = |path: &str, text: &str| std::fs::write(root.join(path), text).unwrap();
        write("Lib/Base.rhai", "fn base() { 1 }");
        write(
            "Lib/Unit.rhai",
            "fn uses() { [\"Lib/Base\"] }\nfn unit() { base() }",
        );
        // A cycle back to Unit is read once.
        write(
            "Lib/Loop.rhai",
            "fn uses() { [\"Lib/Unit\", \"Lib/Loop\"] }",
        );
        let source = "fn uses() { [\"Lib/Unit\", \"Lib/Loop.rhai\"] }\nfn update(ctx) { ctx }";
        let libraries = Project::read_libraries(&root, "Scripts/A.rhai", source).unwrap();
        let paths: Vec<&str> = libraries.iter().map(|(path, _)| path.as_str()).collect();
        assert_eq!(paths, ["Lib/Base.rhai", "Lib/Unit.rhai", "Lib/Loop.rhai"]);
        let missing =
            Project::read_libraries(&root, "Scripts/A.rhai", "fn uses() { [\"Lib/None\"] }");
        assert!(missing.unwrap_err().0.contains("Lib/None"));
        let outside = Project::read_libraries(&root, "Scripts/A.rhai", "fn uses() { [\"../x\"] }");
        assert!(outside.is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
