//! Authoring rules without UI, used by `project_session.*` commands and the
//! scene view. Editor tools themselves are WASM plugins.
pub mod colliders;
pub mod files;
pub mod prefabs;
pub mod scripts;

use crate::shell::ProjectSession;
use axiom_core::Result;

/// Textures and WGSL shaders under the asset root, for material editing.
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
