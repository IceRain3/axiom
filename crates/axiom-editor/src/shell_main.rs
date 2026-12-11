#![forbid(unsafe_code)]

/// Starts in the last project opened (File → Open Project), else in
/// `./assets` (or the current folder).
fn main() -> axiom_core::Result<()> {
    let cwd = std::env::current_dir().map_err(|error| axiom_core::Error(error.to_string()))?;
    let assets = cwd.join("assets");
    let preferences = cwd.join(".axiom/plugin-settings.json");
    let plugins = cwd.join("plugins");
    let default = if assets.is_dir() { assets } else { cwd };
    let (root, scene) = axiom_editor::authoring::projects::Recent::load()
        .last()
        .unwrap_or((default, None));
    axiom_editor::shell::run_project(root, scene, Vec::new(), &preferences, &plugins)
}
