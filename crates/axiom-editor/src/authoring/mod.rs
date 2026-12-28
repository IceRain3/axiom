//! Authoring rules without UI, used by `project_session.*` commands and the
//! scene view. Editor tools themselves are WASM plugins.
pub mod assets;
pub(crate) mod bring;
pub mod colliders;
pub mod data;
pub mod files;
pub mod models;
pub(crate) mod orphans;
pub mod prefabs;
pub mod projects;
pub mod script_menu;
pub mod scripts;
pub mod terrain;

use crate::shell::ProjectSession;
use axiom_core::Result;

/// Textures and WGSL shaders under the asset root, for material editing.
/// Material files (`.amat`) under the asset root, sorted.
pub fn material_files(session: &ProjectSession) -> Vec<String> {
    let files = crate::project_commands::files(session);
    let mut paths: Vec<String> = files["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| entry["dir"] == false)
        .filter_map(|entry| entry["path"].as_str())
        .filter(|path| axiom_assets::surfaces::is_material_file(path))
        .map(str::to_owned)
        .collect();
    paths.sort();
    paths
}

/// Named materials of the scene, then every material file.
pub fn material_choices(session: &ProjectSession) -> Vec<String> {
    let mut choices: Vec<String> = session
        .project()
        .surfaces
        .materials
        .keys()
        .filter(|name| !axiom_assets::surfaces::is_material_file(name))
        .cloned()
        .collect();
    choices.extend(material_files(session));
    choices
}

pub fn material_resources(session: &ProjectSession) -> Result<Vec<String>> {
    let files = crate::project_commands::files(session);
    let mut paths: Vec<String> = files["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| entry["dir"] == false)
        .filter_map(|entry| entry["path"].as_str())
        .filter(|path| {
            let lower = path.to_ascii_lowercase();
            [".png", ".jpg", ".jpeg", ".ppm", ".pnm", ".wgsl"]
                .iter()
                .any(|extension| lower.ends_with(extension))
        })
        .map(str::to_owned)
        .collect();
    paths.sort();
    Ok(paths)
}
