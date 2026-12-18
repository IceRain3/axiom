//! Data assets (`.adata`, Unity's ScriptableObject): a data script's
//! public fields with values, kept as a file and shared by every script
//! whose `data("Script")` field names it.
use super::Project;
use axiom_core::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::{Component, Path, PathBuf};

pub const DATA_EXTENSION: &str = "adata";
/// Largest data asset file.
pub const MAX_DATA_BYTES: u64 = 64 * 1024;

/// A data asset file: the script declaring its fields and the values set.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DataAsset {
    /// The data script (a .rhai with `fn fields()`).
    pub script: String,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub fields: Map<String, Value>,
}

/// A relative `.adata` path inside the asset root.
pub fn check_data_path(path: &str) -> Result<&Path> {
    let relative = Path::new(path);
    if path.is_empty()
        || path.len() > 256
        || path.contains(['\\', ':', '\0'])
        || relative
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
        || relative.extension().and_then(|ext| ext.to_str()) != Some(DATA_EXTENSION)
    {
        return Err(Error(format!(
            "expected a relative .{DATA_EXTENSION} asset path"
        )));
    }
    Ok(relative)
}

impl Project {
    /// The file of a data asset: a regular file inside the asset root.
    pub fn data_asset_file(root: &Path, path: &str) -> Result<PathBuf> {
        let relative = check_data_path(path)?;
        let root = root
            .canonicalize()
            .map_err(|error| Error(error.to_string()))?;
        let joined = root.join(relative);
        let canonical = joined
            .canonicalize()
            .map_err(|error| Error(format!("{path}: {error}")))?;
        if canonical != joined || !canonical.starts_with(&root) || !canonical.is_file() {
            return Err(Error(format!(
                "{path} must be a regular file inside the asset root"
            )));
        }
        Ok(canonical)
    }

    pub fn read_data_asset(root: &Path, path: &str) -> Result<DataAsset> {
        let file = Self::data_asset_file(root, path)?;
        let size = std::fs::metadata(&file)
            .map_err(|error| Error(error.to_string()))?
            .len();
        if size > MAX_DATA_BYTES {
            return Err(Error(format!("{path} is larger than 64 KiB")));
        }
        let text = std::fs::read_to_string(file).map_err(|error| Error(error.to_string()))?;
        let asset: DataAsset =
            serde_json::from_str(&text).map_err(|error| Error(format!("{path}: {error}")))?;
        Ok(asset)
    }

    /// What a data asset holds: its script's fields with the asset's values
    /// (defaults where a value is missing or no longer fits), and the
    /// script's field list.
    pub fn data_values(
        root: &Path,
        path: &str,
    ) -> Result<(
        DataAsset,
        axiom_game::script_fields::ScriptInfo,
        Map<String, Value>,
    )> {
        let asset = Self::read_data_asset(root, path)?;
        let source = Self::read_script(root, &asset.script)
            .map_err(|error| Error(format!("{path}: script {}: {}", asset.script, error.0)))?;
        let info = axiom_game::behaviors::script_info(&source)
            .map_err(|error| Error(format!("{}: {}", asset.script, error.0)))?;
        let values = info
            .fields
            .iter()
            .map(|spec| {
                let value = asset
                    .fields
                    .get(&spec.name)
                    .and_then(|value| axiom_game::script_fields::check_value(spec, value).ok())
                    .unwrap_or_else(|| spec.default.clone());
                (spec.name.clone(), value)
            })
            .collect();
        Ok((asset, info, values))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn data_assets_fill_in_defaults_and_check_paths() {
        let root = std::env::temp_dir().join(format!("axiom-data-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Data")).unwrap();
        std::fs::create_dir_all(root.join("Scripts")).unwrap();
        std::fs::write(
            root.join("Scripts/Stats.rhai"),
            "fn fields() { #{ hp: 10, speed: 2.5, name: \"Goblin\" } }",
        )
        .unwrap();
        std::fs::write(
            root.join("Data/Goblin.adata"),
            json!({"script": "Scripts/Stats.rhai", "fields": {"hp": 30, "speed": "fast"}})
                .to_string(),
        )
        .unwrap();
        let (asset, info, values) = Project::data_values(&root, "Data/Goblin.adata").unwrap();
        assert_eq!(asset.script, "Scripts/Stats.rhai");
        assert_eq!(info.fields.len(), 3);
        assert_eq!(values["hp"], json!(30));
        assert_eq!(values["speed"], json!(2.5), "a bad value falls back");
        assert_eq!(values["name"], json!("Goblin"));
        for bad in ["../x.adata", "Data/Goblin.json", "", "/abs.adata"] {
            assert!(check_data_path(bad).is_err(), "{bad}");
        }
        assert!(Project::read_data_asset(&root, "Data/None.adata").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
