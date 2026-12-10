# WASM plugins

Sandboxed plugins that people and agents add without rebuilding the engine. A plugin is a directory with a manifest and a WebAssembly module. The host installs it as an ordinary engine plugin: its commands appear in `inspect`, the stdio protocol, the agent harness and the editor exactly like native commands, and the same commands drive its editor panels.

## Extension layers

| Layer | Use for | Rebuild needed | Trust |
| --- | --- | --- | --- |
| Native Rust plugins | Core services, frame-critical systems (physics, render), system tools | Engine rebuild | Trusted |
| WASM plugins (`axiom-wasm`) | Tools and extensions: graph editors, block programming, importers, validators, editor panels | Only the plugin (`.wasm`) | Sandboxed |
| Rhai object scripts | Per-object gameplay behaviour | None | Bounded interpreter |

WASM plugins reach the engine only through commands. They do not get typed native services, so hot paths stay native, as required by `AGENTS.md`.

## Quick start

```sh
rustup target add wasm32-unknown-unknown
cargo run -p axiom-cli -- plugin build-all plugins          # build every plugin in place
cargo run -p axiom-cli -- plugin check plugins/state_graph  # manifest, ABI, contract tests
echo '{"id":1,"method":"call","command":"state_graph.add_state","input":{"name":"Idle"}}' | cargo run -p axiom-cli -- --plugins plugins serve
```

New plugin: `axiom plugin new plugins/my_tool my_tool` (joins the `plugins/` workspace), edit it, then `axiom plugin build-all plugins`. The editor loads `./plugins` at start; **Перезагрузить изменённые** in Settings applies rebuilt modules without restarting.

## Directory layout

```
plugins/
  Cargo.toml                workspace of plugin crates (excluded from the engine workspace)
  axiom-plugins.json        host config: approvals, provider selection, disabled ids
  hierarchy_tree/
    Cargo.toml, src/        plugin source
    axiom-plugin.json       manifest
    plugin.wasm             built module (git-ignored; `axiom plugin build-all`)
contracts/
  hierarchy_view.v1.json    role contracts (also searched in plugins/contracts)
```

## Manifest (`axiom-plugin.json`)

```json
{
  "abi": 1,
  "id": "my_tool",
  "version": "0.1.0",
  "name": "Counter",
  "description": "…",
  "module": "plugin.wasm",
  "role": { "name": "inspector_view", "revision": 1 },
  "requires": ["world"],
  "capabilities": ["observe:world.*", "data"],
  "limits": { "fuel": 200000000, "memory_mb": 64 },
  "data_schema": 1
}
```

- `id`: implementation identity, lowercase identifier.
- `role`: optional. A role provider uses the role name as its command namespace and must satisfy the published contract. Without a role the plugin is an extension and uses `id` as namespace.
- `requires`: namespaces (native or WASM) that must be installed first.
- `capabilities`: allowlist; everything else is denied.
  - `observe:<pattern>` read commands; `call:<pattern>` read and write commands. Patterns: `ns.command`, `ns.*`, `*`.
  - `data`: the plugin's own persistent data block.
- `limits`: fuel per entry call (default 200M, max 5G) and memory ceiling (default 64 MiB, max 1 GiB).
- Unknown fields are rejected.

## Approval and selection (`axiom-plugins.json`)

```json
{
  "approved": { "my_tool": ["call:project_session.*", "data"] },
  "select":   { "inspector_view": "my_tool" },
  "disabled": ["old_tool"]
}
```

A plugin with capabilities loads only when every capability is approved for its id (`axiom plugin approve <dir> <id>`). A version that asks for more must be approved again, also for hot reload. The file is host configuration; no engine command can change it, so an agent cannot approve its own plugin. When several plugins provide one namespace, the host loads none until `select` names one. A namespace already provided by a native plugin is not replaced.

## Sandbox

- Interpreter: wasmi; no WASI. Imports other than the five `axiom.*` functions are rejected at load, so there is no file, clock, network, thread or process access.
- Fuel is refilled before each entry call. Exhaustion, traps and ABI violations **fault** the plugin: further calls fail with a clear message until `wasm.reload` or `wasm.restart`. A plugin error (`{"error":…}`) is an ordinary command failure and does not fault it.
- Messages are limited to 1 MiB; nested command calls to 16 levels (`MAX_COMMAND_DEPTH`).
- Calls never block: a reentrant chain into a plugin that is already running is rejected instead of deadlocking.
- Read commands and UI panels run without engine access (`host_unavailable`), so observations cannot change engine state through a plugin.

## ABI revision 1

Guest exports:

| Export | Signature | Notes |
| --- | --- | --- |
| `memory` | memory | |
| `axiom_abi` | `() -> i32` | must return 1 |
| `axiom_alloc` | `(len) -> ptr` | exact buffer, owned by the guest after the call |
| `axiom_describe` | `() -> packed` | `{"commands":[…], "panels":[…]}` |
| `axiom_invoke` | `(name_ptr, name_len, input_ptr, input_len) -> packed` | `{"ok": value}` or `{"error": {"code", "message"}}` |
| `axiom_on_start` / `axiom_on_stop` | `() -> i64` | optional; 0 or packed error |
| `axiom_on_fixed` | `(tick: i64) -> i64` | optional |
| `axiom_on_frame` | `(frame: i64, delta: f64) -> i64` | optional |
| `axiom_save_state` | `() -> packed` | optional; bytes for hot reload |
| `axiom_load_state` | `(ptr, len) -> i64` | optional |

`packed` is `ptr << 32 | len` of a guest buffer valid until the next entry call.

Host imports (module `axiom`): `call(name_ptr, name_len, input_ptr, input_len) -> len`, `data_get() -> len`, `data_set(ptr, len) -> len`, `result(ptr) -> len` (copies the pending response) and `log(level, ptr, len)`. Responses are JSON envelopes with stable error codes: `capability_denied`, `unknown_command`, `command_failed`, `host_unavailable`, `too_large`.

The SDK (`crates/axiom-plugin-sdk`) implements all of this; plugin code writes a `Plugin` impl and `axiom_plugin!(Type)`. Outside wasm32, `host::mock` replaces the engine for unit tests.

## Management commands (`wasm.*`)

| Command | Access | Purpose |
| --- | --- | --- |
| `wasm.plugins` | read | state (active, faulted, skipped), reason, commands, panels, capabilities |
| `wasm.logs` | read | recent log lines of one plugin |
| `wasm.panels` | read | editor panels of active plugins |
| `wasm.reload` | write | hot-swap one plugin from disk |
| `wasm.reload_changed` | write | hot-swap every plugin whose files changed |
| `wasm.restart` | write | fresh instance from disk + start hook, no state transfer |
| `wasm.data_export` / `wasm.data_import` | read / write | all plugin data blocks |

## Hot reload

`wasm.reload` loads the manifest and module again, verifies them, and swaps the instance between commands. The previous version stays active if anything fails: invalid module, unapproved new capabilities, contract violation, or a changed command set (names and access). Changing id, role or requires needs a restart. When both versions export save/load state, the state bytes are handed over (`state_transferred: true`); the start hook is not run again. A faulted plugin is reloaded without state transfer.

## Plugin data and projects

A plugin with the `data` capability owns one block `{"schema": data_schema, "value": …}`. Blocks are engine data, exported with `wasm.data_export` and stored in the project file under `plugin_data`. Blocks of plugins that are not installed are kept verbatim. When the editor opens a project it imports the blocks and restarts plugins, which re-read their block in `on_start`; on save it exports them into the project.

## Role contracts

`contracts/<role>.v<revision>.json`:

```json
{
  "role": "my_role", "revision": 1,
  "commands": [{"name": "add", "access": "write"}, {"name": "value", "access": "read"}],
  "tests": [{"name": "adds", "steps": [
    {"command": "add", "input": {"amount": 4}, "expect": {"equals": {"": 4}}},
    {"command": "add", "input": {"amount": "x"}, "expect": {"ok": false, "error_contains": "invalid_input"}}
  ]}]
}
```

Loading checks the command set (structural check). Behavioural tests run in a fresh engine with only the plugin added when the host supplies an engine factory: `axiom plugin check`, `axiom --plugins` and the CLI listing do; the editor runs the structural check. A role without a published contract is refused, so a plugin cannot invent a role to look official.

## Editor panels

A plugin declares panels in `describe` and implements two commands: `ui_panel` (read, returns a UI tree) and `ui_event` (write, receives `{panel, action, value}`). The tree types are `axiom_plugin_sdk::ui::Ui`: `column`, `row`, `heading`, `label`, `separator`, `button`, `checkbox`, `slider`, `number`, `text_input` (optionally live, with a placeholder), `text_area` (code mode, read-only), `color`, `select`, `hint`, `menu` (optionally full width with a search field), `breadcrumbs`, `image` (a project image), `split` (resizable two-pane layout), `assets` (asset browser), `component` (collapsible block with an icon and a ⋮ menu), `property` (label column and value widgets), `vector` (coloured X/Y/Z fields, events `{axis, value}`), `icon`, `slot` (host content), `graph` and `tree`; buttons can be `selected` or `disabled`.

Extension panels (plugins without a tool role) are dock tabs: open them from **Окно** or the toggles in **Файл → Настройки → Плагины**; like every tab they can be detached into their own OS window. `Description::panel_with_context(id, title, command)` names a read command whose result the host passes to `ui_panel` as `context` each frame (panels cannot call the engine themselves); the manifest must allow observing that command, or loading fails.

### Menu entries and shortcuts

`Description::menu(MenuEntry::new("Правка", "Дублировать", "duplicate").shortcut("Ctrl+D").in_context_menu())` adds an item to an editor menu (an existing one such as **Правка** or **Окно**, or a new top-level menu), binds the shortcut in every editor window while no text field has focus, and optionally repeats the item in object context menus (Hierarchy and Scene). Choosing it calls the plugin's write command `menu` with `{action}`. Clipboard shortcuts (Ctrl+C/X/V, also with Shift) are delivered too: a paste passes the system clipboard text as `clipboard`, and a `menu` result `{"clipboard": "<text>"}` puts text on the system clipboard (at most 4 MiB). At most 32 entries; actions are unique identifiers.

### Edit tools (`edit_tools`)

**Правка** and the object context menus get **Дублировать** (Ctrl+D), **Копировать** (Ctrl+C), **Вырезать** (Ctrl+X), **Вставить** (Ctrl+V, next to the originals), **Вставить как дочерний** (Ctrl+Shift+V, under the selected object, keeping world positions) and **Выделить всё** (Ctrl+A). Copies include children and components (collider, script, camera, material). The clip is also put on the system clipboard as JSON (`{"axiom_objects": ...}`), so objects can be pasted into another editor window or scene. Paste and duplicate are one undo step each; cut deletes through the usual confirmation.

### Lighting window (`lighting_basic`)

**Окно → Освещение** opens a tab beside the Inspector: the scene's light objects (click to select, **+ Directional / Point / Spot Light** to create), sky and reflections, exposure and bloom, and quality switches, plus a reset. Scenes without light objects are lit by a default sun shown in the same window. It reads `project_session.lighting_overview` as its panel context and writes `set_lighting`; every change is validated, undoable and saved with the scene. The view applies lighting without reloading meshes.

### Prefabs (`prefab_basic`)

**Создать префаб** (object context menu or **Правка**) saves the object with its children and components as `Prefabs/<name>.aprefab` and makes it an instance. Drag a `.aprefab` from the Project window into the Scene (placed where the pointer meets the ground, at its authored height) or onto the Hierarchy (under the row, or at the root zone). Instances have a blue icon; the Inspector's **Prefab** section shows the file, whether the instance has changes, **Применить ко всем** (write the file and update every instance), **Отменить** (restore from the file) and **Распаковать**. Each instance keeps its own name, parent and root position. Copies of an instance are instances; renaming or moving the file updates the links. In the Scene you can also drop scripts and sounds onto objects.

### Audio (`audio_basic`)

An **Audio Source** component (Unity's AudioSource) plays a clip — WAV, Ogg Vorbis, MP3 or FLAC up to five minutes — with volume, pitch, loop, **При запуске** (play when the game starts) and **3D-звук** (quieter with distance from the listener and panned left/right, fading out at its range; off for music). Add it from **Добавить объект → Аудио → Audio Source**, **Добавить компонент → Audio Source** on any object, or by dragging a sound file from the Project window onto an object in the Hierarchy. The listener is the game camera. **▶ Играть** in the Inspector previews the clip in the editor. Scripts play or stop their object's sound with `ctx.play_sound = true` / `ctx.stop_sound = true` (the orb template plays a chime when an orb is collected and a looping wind sound). Sound runs on its own thread: clips are decoded there before play and cached; nothing is decoded in a frame or the device callback. A scene has at most 32 sources. Without an output device the game runs silent and the Console says why. Built games play the same sources (`axiom-player` with the `desktop-audio` feature).

A **Particle System** component (Unity's Particle System, simplified) emits particles along its object's +Y axis in a cone (**Разброс**, 180° for all around): continuously (**Повтор** with particles per second) and/or as a **Вспышка при старте**. Each particle lives **Время жизни** seconds, starts at **Скорость**, falls or rises with **Гравитация**, and changes size and colour from start to end of its life. Shapes are a camera-facing square, a cube or a sphere; particles are drawn unlit (their colour times **Яркость**, which blooms above 1 with HDR post-processing) and cast no shadows. **В мировых координатах** off makes particles move with their object. Presets (fire, sparks, smoke, magic, snow, explosion) fill everything at once and **⟳ Перезапустить** starts the preview over. Add it from **Добавить объект → Эффекты → Particle System** or **Добавить компонент → Particle System**; the Inspector section is the `particles_basic` WASM plugin (`particles_section` role, commands `project_session.particles`, `add_particles`, `set_particles`, `remove_particles`, `restart_particles`). Like Unity, the Scene view simulates only selected systems (and those under a selected object) in edit mode; in Play and in built games every system runs with game time, pauses with the game and restarts with it. Scripts emit with `ctx.emit_particles = N` and start or stop with `ctx.play_particles` / `ctx.stop_particles`; when a script destroys its object, the remaining particles and a last burst play out (the orb template bursts sparks when an orb is collected). Simulation is CPU-side with a fixed capacity per system and no JSON per frame: at most 64 systems per scene and 2000 particles per system. No alpha blending, textures, sub-emitters, collision or trails yet.
