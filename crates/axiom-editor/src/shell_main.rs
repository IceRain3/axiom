#![forbid(unsafe_code)]

fn main() -> axiom_core::Result<()> {
    let cwd = std::env::current_dir().map_err(|error| axiom_core::Error(error.to_string()))?;
    let assets = cwd.join("assets");
    let preferences = cwd.join(".axiom/plugin-settings.json");
    let plugins = cwd.join("plugins");
    let root = if assets.is_dir() { assets } else { cwd };
    axiom_editor::shell::run_with_wasm_plugins(root, Vec::new(), &preferences, &plugins)
}
