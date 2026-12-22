# Axiom

<p align="center">
  <img src="Logo.png" alt="Axiom logo" width="512" />
</p>

**The Agent-Native Game Engine.**

Fast by design. Composable by nature. Built for humans and AI agents.

Axiom is an experimental open-source Rust game engine designed to be inspected, controlled and extended by external AI agents. Inspired by the composable architecture of DeepSeek Harness, it treats engine capabilities as discoverable services rather than a fixed collection of AI tools.

AI is a development interface, not a gameplay requirement.

## Principles

- Performance first — no model calls on the frame-critical path.
- Everything is a plugin — explicit contracts and composition.
- Everything is inspectable — discoverable commands and schemas.
- Everything is programmable — structured operations and results.
- Optional harness — shipping games should not require an AI runtime.

## How it is built

- **Core** (`crates/`): composition, typed services and the command bus (`axiom-core`), runtime/ECS, input, rendering, physics, assets, scenes, animation, audio, game runtime, projects, the CLI and the optional agent harness.
- **System plugins** (native, compiled into the editor): window and UI, the GPU Scene View (Unity-style move/rotate/scale gizmos, Q/W/E/R, fly navigation, snapping, undo/redo) with a Game tab shown side by side or in separate OS windows (every tab can be detached) and Play/Pause/Step (edits made during play revert on Stop), Ctrl+S saving, the project service and the Builder. Only what needs native access stays native.
- **WASM plugins** (`plugins/`): every editor tool — Hierarchy, Inspector with its Camera, Collider, Script and Material sections (several selected objects are edited together), a Unity-style Project window (`project_browser`: folder tree, asset grid with previews, search, create/rename/move/delete), the Console (`console_basic`: script `print`/errors with filters, search and collapse) — and extensions: **Правка** tools (`edit_tools`: duplicate, copy/cut/paste, select all with Unity shortcuts), Light objects (`light_basic`: Directional, Point and Spot Light), prefabs (`prefab_basic`: create, place by drag and drop, apply/revert/unpack), Audio Sources (`audio_basic`: wav/ogg/mp3/flac, 2D or 3D, preview, scripts play them), Rigidbody (`rigidbody_basic`: mass, gravity, drag, rolling; triggers and `on_enter`/`on_exit` in scripts), the Lighting window (`lighting_basic`), material files and the asset inspector (`asset_inspector`: `.amat` materials edited live, glTF/GLB import by drag and drop, sound, image and mesh details), Player Input (`player_input`: input actions read by scripts as `ctx.input`), Build Settings (`build_settings`: player name and window, Build / Build and Run) and the `state_graph` node editor. They run in a sandbox with an explicit capability allowlist, follow published role contracts (`contracts/`) and can be hot-swapped without restarting. Adding or changing a tool does not rebuild the engine.
- **Template** (`assets/Templates/orb-run-scripted.ascene` with `assets/Scripts`): one scripted scene to start from.
- **Test fixtures** (`testdata/`): data used only by the test suite.

## Quick start

Install stable Rust and the WebAssembly target once:

```sh
rustup target add wasm32-unknown-unknown
```

Build the editor tools and start the editor (run from the repository root):

```sh
cargo run -p axiom-cli -- plugin build-all plugins
cargo run -p axiom-editor --features desktop --release
```

**Помощь › Создать ярлык** in the editor adds a shortcut with the logo (desktop and Start menu, applications menu or `~/Applications`).

The editor starts in the last opened project (first time: `./assets`); **Файл → Новый проект / Открыть проект / Сохранить проект как** manage projects. Double-click `Templates/orb-run-scripted.ascene` in Project to open the demo scene. **Файл → Настройки → Плагины** lists system plugins, which plugin provides each editor tool, and every WASM plugin with its state, rights and hot reload. First-party plugin rights are pre-approved in `plugins/axiom-plugins.json`.

## Writing a plugin

```sh
cargo run -p axiom-cli -- plugin new plugins/my_tool my_tool   # joins the plugins workspace
# edit plugins/my_tool/src/lib.rs and plugins/my_tool/axiom-plugin.json
cargo run -p axiom-cli -- plugin build-all plugins
cargo run -p axiom-cli -- plugin check plugins/my_tool
```

Then press **Перезагрузить изменённые** in Settings → Plugins, or restart the editor if the plugin is new. A plugin with a role (for example `inspector_view`) replaces that editor tool; without a role it is an extension whose commands and panels appear alongside the others. See [WASM plugins](docs/wasm-plugins.md) for the manifest, capabilities, contracts, ABI, UI widgets and the `project_session.*` commands.

## For agents

The same commands drive the engine for people, plugins and agents.

```sh
cargo run -p axiom-cli -- inspect
cargo run -p axiom-cli -- --plugins plugins serve           # headless JSONL session
cargo run -p axiom-editor --features desktop --release -- --control-stdio   # drive the running editor
```

Each line is a request such as `{"id":1,"method":"call","command":"project_session.nodes","input":{}}`; `inspect` and `describe` list commands with their schemas. See [the protocol](docs/protocol.md) and [the agent harness](docs/harness.md).

## Standalone games

`axiom-player` runs a project without the editor, harness or plugins; the editor's Builder packages it. Verify a package headlessly with `axiom-player --verify`.

## Wiki

How the code works and how to make games with it, in Russian and English: [the wiki](https://github.com/IceRain3/axiom/wiki). Its pages are in [`wiki/`](wiki/) and published from `main`; edit them there. The same pages are in `wiki/ru` and `wiki/en`. Tests run every script example, check the `ctx` reference against the engine and compare the component and command pages with the editor (`AXIOM_WRITE_WIKI=1 AXIOM_TEST_PLUGINS=$PWD/plugins cargo test -p axiom-editor --features desktop --lib wiki_` rewrites those).

## Development

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
(cd plugins && cargo test)
```

CI also builds all plugins for wasm32, runs their contracts and an end-to-end editor test with the real modules, audits standalone game dependencies and verifies the template as a standalone game on Windows, Linux and macOS. Subsystem notes are in [docs/](docs/), starting with [architecture](docs/architecture.md).

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
