#![forbid(unsafe_code)]

/// Starts in the last project opened (File → Open Project), else in
/// `./assets`, else in a new project in `./game`.
fn main() -> axiom_core::Result<()> {
    let cwd = std::env::current_dir().map_err(|error| axiom_core::Error(error.to_string()))?;
    let preferences = cwd.join(".axiom/plugin-settings.json");
    let plugins = cwd.join("plugins");
    let recent = axiom_editor::authoring::projects::Recent::load();
    let (root, scene) = axiom_editor::authoring::projects::startup(&cwd, &recent)?;
    axiom_editor::shell::run_project(root, scene, Vec::new(), &preferences, &plugins)
}
