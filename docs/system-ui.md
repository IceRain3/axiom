# First system plugin: UI (v0.71)

Launch the default authoring application:

```powershell
cargo run --locked -p axiom-editor --features desktop --release
```

The window is intentionally empty except for a menu and status bar. File contains Open Project, Save Project and Settings (Russian labels). About contains the AXIOM version and a clickable repository link. The in-app bounded file picker lists directories and JSON files and permits direct absolute or relative paths. Open asks for the explicit resource root (defaults to the repository assets directory when available). A project is loaded and its assets validated before the active session is replaced. Save writes a new .axiom.json snapshot through Project::save_new; it refuses to overwrite an existing file. An empty initial project can be saved and reopened. Settings applies a light/dark theme and UI zoom for the current process only; no settings file is written. The browser link uses the fixed repository URL and the OS application association.

## Native role contract

The authoring host requires project_session revision 1 and ui revision 1. The project provider registers ProjectSession, with one authoritative axiom-project::Project, resource root and optional saved file path. The default UI is a genuine Provider named ui, implementation system_ui, revision 1. It registers UiDriver, a trusted Rust run function. The host can pass a compatible Provider to shell::build or shell::run instead of the default; the same ProjectSession remains registered. Composition rejects incompatible revisions or missing dependencies. A provider with no UiDriver fails before startup. The authoring host starts and shuts down Application; the selected driver owns the OS event loop, and the default advances the Application on redraw. It uses the existing wgpu surface lifecycle via WindowSurface, with no 3D renderer or demo scene. Surface recovery and minimized windows do not consume pending UI textures. No editor features are included in standalone game dependencies.

The former monolithic validation application is still built and available as:

```powershell
cargo run --locked -p axiom-editor --bin axiom-editor-legacy --features desktop --release
```

No viewport, hierarchy, inspector, animator, asset browser panel, plugin-manager GUI, runtime dynamic loading, external code execution or new language runtime in this milestone. Project and provider tests run without opening a device. Physical window appearance, OS browser launch and interaction require maintainer verification. Core hardware acceptance remains open by explicit maintainer decision.
