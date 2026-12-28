//! The asset inspector's context: what a selected resource is, with the
//! details its kind has (a material file's definition, image size, sound
//! length, mesh size). Decoding results are cached by path, size and
//! modification time, so the panel can be refreshed every frame.
use crate::shell::ProjectSession;
use axiom_core::{Error, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::SystemTime;

type Stamp = (Option<SystemTime>, u64);

/// Decoded details by path.
static DETAILS: Mutex<Option<HashMap<String, (Stamp, Value)>>> = Mutex::new(None);
const MAX_CACHED: usize = 64;

pub fn context(session: &ProjectSession, path: &str) -> Result<Value> {
    let file = crate::authoring::files::resolve(session.root(), path, false)?;
    let metadata = std::fs::metadata(&file).map_err(|error| Error(error.to_string()))?;
    let directory = metadata.is_dir();
    let kind = crate::authoring::files::kind_in(session.root(), path, directory);
    let stamp = (metadata.modified().ok(), metadata.len());
    let details = if directory {
        Value::Null
    } else {
        cached(path, stamp, || details(session, path, kind, &file))
    };
    let mut context = json!({
        "path": path,
        "kind": kind,
        "size": metadata.len(),
        "dir": directory,
        "uses": crate::authoring::files::references(session.project(), path),
    });
    if let (Some(context), Some(details)) = (context.as_object_mut(), details.as_object()) {
        context.extend(details.clone());
    }
    match kind {
        "material" => {
            context["resources"] = json!(crate::authoring::material_resources(session)?);
        }
        "model" if crate::authoring::models::is_model(path) => {
            let prefab = crate::authoring::models::prefab_path(path);
            let imported = prefab
                .as_ref()
                .is_some_and(|prefab| session.root().join(prefab).is_file());
            // The model's animation clips (anim-N.aanim in its folder).
            let folder = prefab
                .as_deref()
                .map(|prefab| prefab.trim_end_matches(".aprefab").to_owned());
            let mut clips: Vec<(usize, String)> = folder
                .as_ref()
                .and_then(|folder| std::fs::read_dir(session.root().join(folder)).ok())
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|entry| {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let number = name
                        .strip_prefix("anim-")?
                        .strip_suffix(".aanim")?
                        .parse()
                        .ok()?;
                    Some((number, format!("{}/{name}", folder.as_deref()?)))
                })
                .collect();
            clips.sort();
            let clips: Vec<Value> = clips
                .into_iter()
                .take(64)
                .map(|(_, path)| match session.clip_info(&path) {
                    Ok(info) => json!({"path": path, "name": info.name, "duration": info.duration}),
                    Err(error) => json!({"path": path, "error": error}),
                })
                .collect();
            context["model_file"] = json!({"prefab": prefab, "imported": imported, "clips": clips});
            context["avatar"] = crate::authoring::models::avatar_context(session, path);
            context["import"] = crate::authoring::models::settings_context(session.root(), path);
        }
        // Known by their names, but only their own programs read them.
        "model" => context["unsupported"] = json!(true),
        "avatar" => {
            context["avatar"] = crate::authoring::models::avatar_context(session, path);
        }
        "data" if path.ends_with(".adata") => {
            context["data_asset"] = crate::authoring::data::context(session, path);
        }
        // A script with fields can make data assets.
        "script" => {
            let fields = axiom_project::Project::read_script(session.root(), path)
                .ok()
                .and_then(|source| axiom_game::behaviors::script_info(&source).ok())
                .map_or(0, |info| info.fields.len());
            context["script_fields"] = json!(fields);
        }
        "audio" => {
            context["previewing"] =
                json!(session.audio().previewing() == Some(crate::project_commands::FILE_PREVIEW));
        }
        _ => {}
    }
    Ok(context)
}

fn cached(path: &str, stamp: Stamp, compute: impl FnOnce() -> Value) -> Value {
    let Ok(mut cache) = DETAILS.lock() else {
        return compute();
    };
    let cache = cache.get_or_insert_with(HashMap::new);
    if let Some((known, value)) = cache.get(path) {
        if *known == stamp {
            return value.clone();
        }
    }
    let value = compute();
    if cache.len() >= MAX_CACHED {
        cache.clear();
    }
    cache.insert(path.to_owned(), (stamp, value.clone()));
    value
}

fn details(session: &ProjectSession, path: &str, kind: &str, file: &std::path::Path) -> Value {
    let result: Result<Value> = match kind {
        "material" => axiom_assets::surfaces::MaterialFile::load(session.root(), path)
            .map(|material| json!({ "material": material })),
        "image" => image::image_dimensions(file)
            .map(|(width, height)| json!({"image": {"width": width, "height": height}}))
            .map_err(|error| Error(error.to_string())),
        "audio" => axiom_audio::Clip::load(file).map(
            |clip| json!({"audio": {"seconds": clip.seconds(), "sample_rate": clip.sample_rate()}}),
        ),
        "data" if path.to_ascii_lowercase().ends_with(".json") => {
            // A mesh manifest: its size; other JSON has no details.
            let mut store = axiom_assets::AssetStore::default();
            match store
                .load(session.root(), std::path::Path::new(path))
                .and_then(|id| store.get(id))
            {
                Ok(asset) => Ok(json!({"model": {
                    "vertices": asset.mesh.vertices.len(),
                    "triangles": asset.mesh.indices.len() / 3,
                }})),
                Err(_) => Ok(json!({})),
            }
        }
        _ => Ok(json!({})),
    };
    result.unwrap_or_else(|error| json!({ "error": error.0 }))
}
