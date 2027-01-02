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
- Fuel is refilled before each entry call. Exhaustion, traps and ABI violations **fault** the plugin: further calls fail with a clear message until `wasm.reload` or `wasm.restart`. Its hooks are left out meanwhile and the application goes on; an error a hook returns stops the plugin in the same way. The editor shows the error in the place of its panel, with a button that starts it again. A plugin error (`{"error":…}`) is an ordinary command failure and does not fault it.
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

## Languages

The editor is shown in Russian or English (**Файл › Настройки › Общие › Язык**). Every text a plugin's UI tree, panel title or menu entry holds is looked up in `crates/axiom-editor/lang/ru.json` and `en.json` when it is drawn; a text without a translation is shown as written. Select options and actions reach the plugin as it wrote them, whatever is shown.

A plugin brings its own words in `lang/ru.json` and `lang/en.json` beside its manifest: `{"written": "shown"}`. `{}` in a key stands for anything; in the translation `{}` puts it back and `{t}` translates it too. A plugin's words never replace the editor's. First-party plugins write Russian texts and Unity's English component names; the test `every_russian_text_has_english` keeps `en.json` complete.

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

A plugin declares panels in `describe` and implements two commands: `ui_panel` (read, returns a UI tree) and `ui_event` (write, receives `{panel, action, value}`). The tree types are `axiom_plugin_sdk::ui::Ui`: `column`, `row`, `heading`, `label`, `separator`, `button`, `checkbox`, `slider`, `number`, `text_input` (optionally live, with a placeholder), `text_area` (code mode, read-only), `color`, `select`, `hint`, `menu` (optionally full width with a search field), `breadcrumbs`, `image` (a project image), `split` (resizable two-pane layout), `assets` (asset browser), `component` (collapsible block with an icon and a ⋮ menu), `property` (label column and value widgets; a leading checkbox sits at the end of the label column, its text as tooltip — the Inspector's scale lock), `vector` (coloured X/Y/Z fields, events `{axis, value}`), `icon`, `slot` (host content), `plot` (a line chart with an optional dashed reference line), `graph` and `tree`; buttons can be `selected` or `disabled`.

Extension panels (plugins without a tool role) are dock tabs: open them from **Окно** or the toggles in **Файл → Настройки → Плагины**; like every tab they can be detached into their own OS window. `Description::panel_with_context(id, title, command)` names a read command whose result the host passes to `ui_panel` as `context` each frame (panels cannot call the engine themselves); the manifest must allow observing that command, or loading fails.

A **window panel** (`Description::window_with_context(id, title, command)`) is a settings window instead: it is not listed in **Окно**, opens in its own OS window (like **Настройки**) from a menu item made with `MenuEntry::opens(menu, label, panel)` and closes with its window — Player Input and Build Settings work this way. An `opens` item runs no action, so a plugin with only such items needs no `menu` command.

### Menu entries and shortcuts

`Description::menu(MenuEntry::new("Правка", "Дублировать", "duplicate").shortcut("Ctrl+D").in_context_menu())` adds an item to an editor menu (an existing one such as **Правка** or **Окно**, or a new top-level menu), binds the shortcut in every editor window while no text field has focus, and optionally repeats the item in object context menus (Hierarchy and Scene). Choosing it calls the plugin's write command `menu` with `{action}`. Clipboard shortcuts (Ctrl+C/X/V, also with Shift) are delivered too: a paste passes the system clipboard text as `clipboard`, and a `menu` result `{"clipboard": "<text>"}` puts text on the system clipboard (at most 4 MiB). At most 32 entries; actions are unique identifiers. `.order(n)` places an item among the plugin items of its menu (lower first, −1000…1000; equal orders keep the plugin order). `.icon(name)` gives the item an icon where the editor shows them: Add Component lists each component with its Inspector icon (an identifier such as `rigidbody` or `ui_image`; the component plugins pass the icon of their section), and component menu items of a panel (`MenuItem::icon`) work the same way. Component menu items can also be listed under a heading on their page (`.section(…)`), carry a short note (`.note("×2")`), be shown disabled (`.disabled(true)`) or ask for a name first (`.prompt(default)`: the popup shows a name field and the action gets the text as its value). `.order(n)` places an item before the usual order by section and name, `.hint(text)` says where it comes from (hover text and search results), `.star(lit, action)` draws a star that sends its new state without closing the menu, and `.option()` marks a setting of the menu itself: choosing it keeps the menu open and search skips it.

### Edit tools (`edit_tools`)

**Правка** and the object context menus get **Дублировать** (Ctrl+D), **Копировать** (Ctrl+C), **Вырезать** (Ctrl+X), **Вставить** (Ctrl+V, next to the originals), **Вставить как дочерний** (Ctrl+Shift+V, under the selected object, keeping world positions) and **Выделить всё** (Ctrl+A). Copies include children and components (collider, script, camera, material). The clip is also put on the system clipboard as JSON (`{"axiom_objects": ...}`), so objects can be pasted into another editor window or scene. Paste and duplicate are one undo step each; cut deletes through the usual confirmation.

### Lighting window (`lighting_basic`)

**Окно → Освещение** opens a tab beside the Inspector: the scene's light objects (click to select, **+ Directional / Point / Spot Light** to create), sky and reflections, exposure and bloom, and quality switches, plus a reset. Scenes without light objects are lit by a default sun shown in the same window. It reads `project_session.lighting_overview` as its panel context and writes `set_lighting`; every change is validated, undoable and saved with the scene. The view applies lighting without reloading meshes.

### Prefabs (`prefab_basic`)

**Создать префаб** (object context menu or **Правка**) saves the object with its children and components as `Prefabs/<name>.aprefab` and makes it an instance. Drag a `.aprefab` from the Project window into the Scene (placed where the pointer meets the ground, at its authored height) or onto the Hierarchy (under the row, or at the root zone). Instances have a blue icon; the Inspector's **Prefab** section shows the file, whether the instance has changes, **Применить ко всем** (write the file and update every instance), **Отменить** (restore from the file) and **Распаковать**. Each instance keeps its own name, parent and root position. Copies of an instance are instances; renaming or moving the file updates the links. In the Scene you can also drop scripts and sounds onto objects.

### Audio (`audio_basic`)

An **Audio Source** component (Unity's AudioSource) plays a clip — WAV, Ogg Vorbis, MP3 or FLAC of any length — with volume, pitch, loop, **При запуске** (play when the game starts) and **3D-звук** (quieter with distance from the listener and panned left/right, fading out at its range; off for music). Add it from **Добавить объект → Аудио → Audio Source**, **Добавить компонент → Audio Source** on any object, or by dragging a sound file from the Project window onto an object in the Hierarchy. The listener is the game camera. **▶ Играть** in the Inspector previews the clip in the editor. Scripts play or stop their object's sound with `ctx.play_sound = true` / `ctx.stop_sound = true` (the orb template plays a chime when an orb is collected and a looping wind sound). Sound runs on its own thread: clips are decoded there before play and cached; nothing is decoded in a frame or the device callback. A scene has at most 32 sources. Without an output device the game runs silent and the Console says why. Built games play the same sources (`axiom-player` with the `desktop-audio` feature).

Audio components (Unity's Audio Filters, Listener and Reverb Zone) are the `audio_effects` WASM plugin (`audio_effects_section` role, commands `project_session.audio_effects`, `set_audio_effects`, `add_audio_component` with `kind` and optional `ids`, `remove_audio_component`). **Добавить компонент → Аудио** lists Audio Chorus/Distortion/Echo/High Pass/Low Pass/Reverb Filter, Audio Listener, Audio Reverb Zone and Audio Source. A filter on an object with an Audio Source processes that source (order: distortion → low pass → high pass → chorus → echo → reverb); filters on the **Audio Listener** object process everything heard. The Listener moves hearing from the game camera to its object (right ear along its +X); a scene has one, and adding it elsewhere moves it. A **Reverb Zone** adds reverb to what the listener hears: full inside **Мин. дист.**, fading out at **Макс. дист.** (the strongest zone wins). Limits: up to 8 filtered sources play at once (others play unfiltered), echo delay up to 1000 ms, 64 objects with audio components per scene. The DSP is allocation-free on the audio thread (RBJ biquads, a delay line, Freeverb comb/allpass) and built games run it too. Stored as `audio_effects` in the project (absent when empty).

A **Particle System** component (Unity's Particle System, simplified) emits particles along its object's +Y axis in a cone (**Разброс**, 180° for all around): continuously (**Повтор** with **Частиц/сек**) and/or as a **Вспышка** when it starts. Each particle lives **Жизнь, с** seconds, starts at **Скорость**, falls or rises with **Гравитация**, and changes size (**Размер**: X at birth, Y at death) and colour from start to end of its life. Shapes are a camera-facing point, a cube or a sphere. A point is soft and round (**Мягкий край**, `soft_edges`), a square, or an image of the project (**Картинка**, `texture`). The alpha of the colours is the opacity; **Смешивание** (`blend`) mixes a particle with what is behind (`alpha`) or adds it as light (`additive`). All particles of a view are drawn far ones first, over the sprites, and write no depth. Particles are drawn unlit (their colour times **Яркость**, which blooms above 1 with HDR post-processing) and cast no shadows. **В мире** off makes particles move with their object. Presets (fire, sparks, smoke, magic, snow, explosion) fill everything at once and **⟳ Перезапустить** starts the preview over. Add it from **Добавить объект → Эффекты → Particle System** or **Добавить компонент → Particle System**; the Inspector section is the `particles_basic` WASM plugin (`particles_section` role, commands `project_session.particles`, `add_particles`, `set_particles`, `remove_particles`, `restart_particles`). Like Unity, the Scene view simulates only selected systems (and those under a selected object) in edit mode; in Play and in built games every system runs with game time, pauses with the game and restarts with it. Scripts emit with `ctx.emit_particles = N` and start or stop with `ctx.play_particles` / `ctx.stop_particles`; when a script destroys its object, the remaining particles and a last burst play out (the orb template bursts sparks when an orb is collected). Simulation is CPU-side with a fixed capacity per system and no JSON per frame: at most 1024 systems per scene and 2000 particles per system. No sub-emitters, collision or trails yet.

Effect components (Unity's **Add Component › Эффекты**), each its own WASM plugin listed there through a `"Компонент/Эффекты"` menu entry:

- **Halo** (`halo_basic`, `halo_section`): a soft camera-facing glow of **Цвет**, **Размер** (diameter) and **Яркость**.
- **Lens Flare** (`lens_flare_basic`, `lens_flare_section`): the engine's built-in flare (glow, streak, ring, ghosts mirrored through the screen centre), hidden when the depth buffer shows something in front of the source; **Как солнце** makes it directional (from infinitely far along the object's −Z). Unity's Flare assets are not supported.
- **Line Renderer** (`line_renderer`, `line_renderer_section`): a camera-facing ribbon through 2–256 points edited in the Inspector (local or world space, loop), width and colour from start to end, alpha or additive blending, soft edges.
- **Trail Renderer** (`trail_renderer`, `trail_renderer_section`): a ribbon behind a moving object; points live **Время** seconds and are added every **Мин. шаг** metres (up to 512). In the Scene view trails follow selected objects (as in Unity); in Play and built games every trail runs with game time.
- **Projector** (`projector_basic`, `projector_section`): casts a soft disc, a square or a project PNG/JPEG (its alpha is the mask) onto the opaque surfaces inside its perspective or orthographic frustum along the object's −Z: **Затемнение** (multiply, blob shadows), **Свет** (additive) or **Наклейка** (alpha decals), fading towards the far plane. The frustum is drawn when the object is selected. Images are decoded once when first used; an unreadable one is reported in the Console.
- **Visual Effect** (`visual_effect`, `visual_effect_section`): GPU-simulated particles (a compute shader; up to 131 072 per effect, 16 effects per scene) with the VFX Graph contexts as settings instead of a node graph — Spawn (capacity, rate, burst, looping), Initialize (point/sphere/cone/box, lifetime and speed ranges), Update (gravity, drag, noise, swirl around the object's +Y) and Output (colour and size over life, brightness, alpha or additive) — and presets. It plays in the Scene view and with game time in Play; **⟳ Перезапустить** restarts it.

Commands: `project_session.<kind>` (section context `{id, kind, settings, selection, images, playing}`), `set_effect {id, kind, settings}`, `add_effect {kind, ids?}` and `remove_effect {id, kind}` with kind `halo`, `lens_flare`, `line_renderer`, `trail_renderer`, `projector` or `visual_effect`; `restart_particles` also restarts trails and Visual Effects. Components are stored as `effects` in the project (absent when empty), copied, deleted and instanced with their objects. Limits per scene: 64 halos, 16 lens flares, 64 lines, 64 trails, 32 projectors, 16 Visual Effects. Scripts cannot drive effects yet.

The sections are built with the SDK's `form` module: a `&[Field]` list (slider, number, integer, toggle, colour, pair, vector, choice, `flags2` — two labelled checkboxes for a `[bool; 2]`, `optional` — a number or `null` switched by a checkbox, `vector4` — four numbers with their own axis letters; optionally shown `when` a condition holds) gives the property rows (`form::rows`) and applies an edit with the field's limits (`form::apply`); `form::targets` applies it to every selected object.

Event components (Unity's **Add Component › События**), each its own WASM plugin listed there through a `"Компонент/События"` menu entry:

- **Event System** (`event_system`, `event_system_section`): one per scene; **Первый выбор** (selected when the game starts), **Навигация** (send move/submit/cancel) and the drag threshold in pixels. Without a Standalone Input Module on the same object nothing is processed (the section says so).
- **Standalone Input Module** (`standalone_input_module`, `standalone_input_module_section`): the mouse and the navigation actions of the project (**Горизонталь**, **Вертикаль**, **Подтвердить**, **Отмена** picked from Player Input actions), repeat delay and rate. Adding it adds the Event System to its object, as Unity's RequireComponent does; the Event System cannot be removed while the module is there.
- **Physics Raycaster** (`physics_raycaster`, `physics_raycaster_section`): on an object with a Camera (refused elsewhere); casts through that camera into colliders, with a layer mask and a distance.
- **Graphic Raycaster** (`graphic_raycaster`, `graphic_raycaster_section`): on a Canvas it hits the canvas's laid-out UI rectangles (topmost first, skipping Canvas Groups that do not block raycasts; see [ui-layout.md](ui-layout.md)); on any other object it finds the visible objects (local mesh boxes) of its object's hierarchy under the pointer through the camera showing the game; colliders in front can block them, **Лицевые** keeps only objects whose +Z faces away from the camera (Unity's Ignore Reversed Graphics).
- **Event Trigger** (`event_trigger`, `event_trigger_section`): a list of events (Unity's names, added with **Добавить событие…**), each with an action — a script function `(ctx, event)` of a target object (the target's functions are offered), play/stop sound or particles, play an Animator clip, destroy, select.

**Добавить объект → UI → Event System** creates an `EventSystem` object with both components. Scripts get `on_<event>(ctx, event)` hooks, `ctx.hovered`, `ctx.selected` and `ctx.select` (see [scripting.md](scripting.md#pointer-and-navigation-events)). The editor's Game tab and the built player pass the mouse (position, buttons with presses and releases between frames, wheel) to the game every frame; events are computed inside the fixed step. Commands: `project_session.<kind>` (section context `{id, kind, settings, selection, objects, actions, functions, has_camera, event_system, playing}`), `set_event_component`, `add_event_component {kind, ids?}`, `remove_event_component` with kind `event_system`, `standalone_input_module`, `physics_raycaster`, `graphic_raycaster` or `event_trigger`. Stored as `events` in the project. Not yet: touch input, Unity's automatic navigation between Selectables (a `move` handler selects the next object itself with `ctx.select`), BaseInput overrides.

Layout components (Unity's **Add Component › Layout**, here **Макет**), one plugin each with a `"Компонент/Макет"` entry: **Rect Transform** (`rect_transform`: anchors with presets, position, size, pivot, rotation, scale; anchors stay ordered), **Canvas** (`canvas_basic`: render mode, sort order, pixel perfect), **Canvas Scaler** (`canvas_scaler`: constant pixel size, scale with screen size, constant physical size; adding it adds the Canvas), **Canvas Group** (`canvas_group`), **Horizontal / Vertical Layout Group** (`horizontal_layout_group`, `vertical_layout_group`: padding Л П В Н, spacing, alignment, reverse, control child size, use child scale, force expand), **Grid Layout Group** (`grid_layout_group`), **Layout Element** (`layout_element`: optional min / preferred / flexible sizes, ignore layout), **Content Size Fitter** (`content_size_fitter`) and **Aspect Ratio Fitter** (`aspect_ratio_fitter`). Sections show the object's laid-out size for the reference screen and which parent group drives it. **Добавить объект → UI → Canvas** creates a screen Canvas with Rect Transform, Canvas Scaler and Graphic Raycaster, plus an `EventSystem` object when the scene has none; empty objects created inside a canvas get a Rect Transform. Commands: `project_session.<kind>` (context `{id, kind, settings, selection, canvas {id, render_mode, is_self}, screen, rect {size, screen}, driven_by, playing}`), `set_ui_component`, `add_ui_component {kind, ids?}`, `remove_ui_component`. Stored as `ui` in the project. See [ui-layout.md](ui-layout.md).

UI graphics and controls (Unity's **Add Component › UI**), one plugin each with a `"Компонент/UI"` entry and the same commands: **Image** (`ui_image`: picture, colour, simple / sliced / tiled / filled), **Raw Image** (`ui_raw_image`), **Text** (`ui_text`), **Mask** (`ui_mask`), **Rect Mask 2D** (`ui_rect_mask_2d`), **Outline** (`ui_outline`), **Shadow** (`ui_shadow`), **Position As UV1** (`ui_position_as_uv1`), **Selectable** (`ui_selectable`), **Button** (`ui_button`), **Toggle** (`ui_toggle`), **Toggle Group** (`ui_toggle_group`), **Slider** (`ui_slider`), **Scrollbar** (`ui_scrollbar`), **Scroll Rect** (`ui_scroll_rect`), **Dropdown** (`ui_dropdown`: options added, renamed and removed in the section) and **Input Field** (`ui_input_field`). Controls show their Selectable fields (interactable, colour tint transition, target graphic) and lists of script calls (object and function, picked from the scripts' two-parameter functions); their context adds `objects`, `images` and `functions`. See [ui-controls.md](ui-controls.md).

Mesh components (Unity's **Add Component › Mesh**, here **Меш**), one plugin each with a `"Компонент/Меш"` entry: **Mesh Filter** (`mesh_filter`: the object's mesh — a built-in primitive or a model mesh of the project, or none; skinned meshes are not offered), **Mesh Renderer** (`mesh_renderer`: on/off, cast shadows off / on / shadows only, receive shadows, the material) and **Skinned Mesh Renderer** (`skinned_mesh_renderer`: the same for a rigged model's mesh, plus bones per vertex and Update When Offscreen — the player skips deforming a skinned mesh whose box is outside the camera's view unless it is set, the editor always deforms; shows the bone count and root bone). Shadow options are per instance: an instance colour alpha of 3–6 marks no cast, no receive, neither, or shadows only (`axiom_render::scene3d::shadow_alpha`). An object's mesh is its node's asset; objects with a mesh have a renderer unless it was removed. Commands: `project_session.mesh_filter` / `mesh_renderer` / `skinned_mesh_renderer` (contexts), `set_mesh {id, mesh}`, `set_mesh_component {id, kind, settings}`, `add_mesh_component {kind, ids?}`, `remove_mesh_component {id, kind}`. Stored as `meshes` in the project (only settings that differ, removed renderers and empty filters).

Navigation components (Unity's **Add Component › Navigation**, **Навигация**), one plugin each: **NavMesh Agent** (`nav_mesh_agent`: speed, angular speed, acceleration, stopping distance, auto braking, radius, height, base offset, avoidance and priority, Off Mesh Links, slope and step for baking, and a target object to follow), **NavMesh Obstacle** (`nav_mesh_obstacle`: box or capsule, carving with move threshold and stationary time) and **Off Mesh Link** (`off_mesh_link`: start and end objects, cost, both ways, activated, following moving ends). The agent section shows the baked floor size and warns when the agent stands off the floors; the link section warns when an end is not near them. The Scene view outlines the floors in blue and draws links as green arcs and agents as their cylinders. Commands: `project_session.nav_mesh_agent` / `nav_mesh_obstacle` / `off_mesh_link`, `set_nav_component`, `add_nav_component`, `remove_nav_component`. Stored as `navigation`. See [navigation.md](navigation.md).

Miscellaneous components (Unity's **Add Component › Miscellaneous**, here **Разное**), one plugin each with a `"Компонент/Разное"` entry (see [miscellaneous.md](miscellaneous.md)): **Position / Rotation / Scale / Parent / Aim / Look At Constraint** (`position_constraint`, `rotation_constraint`, `scale_constraint`, `parent_constraint`, `aim_constraint`, `look_at_constraint`: sources with weights, active, weight, offset, axes and the kind's own fields; **Активировать** / **Обнулить** call `activate_constraint`), **Animation** (`animation_legacy`: the legacy player — clips, default clip, play automatically, wrap mode, speed; `add_animation` / `set_animation`), **Billboard Renderer** (`billboard_renderer`), **Sprite Shape Renderer** (`sprite_shape_renderer`), **Sprite Mask** (`sprite_mask`), **Particle System Force Field** (`particle_system_force_field`), **Wind Zone** (`wind_zone`), **Grid** (`grid`), **Volume** (`volume`) and **Terrain** (`terrain`), the last eight through `set_effect` / `add_effect` / `remove_effect`. **Animator** is the existing `animator_basic` plugin, listed in the same group.

Input components (Unity's **Add Component › Ввод**), one plugin each with a `"Компонент/Ввод"` entry: **Player Input** (`player_input_component`, `player_input_section`: device scheme and behavior; shows the player's number) and **Player Input Manager** (`player_input_manager`, `player_input_manager_section`: join on any button / the join action / manually, maximum players, joining open, leave on disconnect). See [input.md](input.md#devices-player-input-and-player-input-manager). Commands: `project_session.player_input` / `player_input_manager` (context `{id, kind, settings, selection, actions, gamepad_bindings, players, manager, playing}`), `set_player_component`, `add_player_component {kind, ids?}`, `remove_player_component`. Stored as `players` in the project. The plugin `player_input` (the project-wide input actions window) is a different thing: it now also offers the gamepad controls.

An **Animator** component (Unity's Animator, simplified) plays the clips of an imported model (`.aanim`, see [gltf-import.md](gltf-import.md)) on its object's children. Clips find bones by name path from the Animator's object, so renaming or deleting a bone only drops its channels (the Inspector counts them in `status.missing`); an Animator's hierarchy stops at a child with its own Animator. Importing a glTF or FBX with animations adds one to the model's root with every clip; **Добавить компонент → Animator** adds one with the `.aanim` files beside the meshes under the object. The Inspector section is the `animator_basic` WASM plugin (`animator_section` role, commands `project_session.animator`, `add_animator`, `set_animator`, `remove_animator`, `preview_animator`): **▶** previews a clip in the Scene view in Edit mode (looping, nothing saved; ■ stops), **Старт** picks the clip played when the game starts, **×** removes a clip and the drop-down adds any `.aanim` of the project; **Скорость** (negative plays backwards), **Повтор** and **При запуске**; layers (`layers` of `AnimatorSettings`) play clips of their own on some bones over the main one, by weight, in its place or added to it. Scripts play, make and stop them and add clips read off the frame (`script_animation.rs`). In Play and in built games every Animator runs at the fixed step, pauses with the game and restarts with it; objects under an animated bone (a sword in a hand) follow it, and physics bodies keep their simulated pose. Skinned meshes (`"skin"` in a material manifest) are deformed by the graphics card (by the CPU where it cannot) from their bones' world matrices whenever those change, each skinned object with its own GPU copy of the mesh, in the Scene view, Play and the player alike; the bones are found from the nearest ancestor that holds all of them. Clips of another model play too: by bone name for the same skeleton, retargeted for another humanoid (marked «Humanoid», see [gltf-import.md](gltf-import.md#fbx-and-mixamo)). Scripts on the Animator's object or below switch clips by name with `ctx.play_animation = "Run"` (repeating the current clip does not restart it) and stop with `ctx.stop_animation = true`; `ctx.play_animation("Run", 0.2)` goes over to the clip within 0.2 seconds (at most 10), the clip being left going on meanwhile (Unity's `CrossFadeInFixedTime`). The `animation_window` extension panel (**Окно → Анимация**, **✎** at a clip) edits clips: `axiom_animation::edit` has the pure operations on a `ModelClip` (keys, a shift of a whole clip, two-bone IK, holding a limb, baking a retargeted clip), `ProjectSession` (`shell/animation.rs`) the open clip, its pose, undo (`Step::Clips`) and files, `Ui::Timeline` draws rows of keys. Commands: `animation_window`, `open_animation`, `set_animation_view`, `pose_bone`, `animation_keys`, `set_animation_length`, `pin_bone`, `new_animation`, `save_animation`, `revert_animation`. While a clip is open `set_transform` on what it moves records into it, or fails when recording is off. Changed clips are kept in memory, used by previews and given to the running game (`GameRuntime::replace_clip`). **Аватар** picks the `.aavatar` of the skeleton (see [gltf-import.md](gltf-import.md#fbx-and-mixamo)). With `root_motion` the way of a clip over the ground (`axiom_animation::root_motion`) is taken out of the pose and moves the object. At most 256 bones per skin. An Animator may be led by a controller (`.acontroller`, `axiom_animation::controller`): the plugin `animator_graph` edits its graph with `animator_graph`, `open_animator_graph`, `new_animator_graph`, `set_animator_graph` (the whole of it, checked, one step to undo), `save_animator_graph` and `try_animator_parameter`; `axiom_game::animator_machine` runs it.

The **Add Object** window is the `object_catalog` plugin (`object_catalog_view` role): categories, live search and a tile per object type; a click calls `project_session.add_object` with the window's target (`add_object_target`: the scene root or the right-clicked parent) and then `close_add_object`; a failure stays in the footer. The host opens and sizes the window and closes it on Esc; the plugin draws only while it is open. Without the plugin the built-in catalog is shown. Object types offered by other plugins can be added to the list without changing the editor.

### Rigidbody and triggers (`rigidbody_basic`)

**Добавить компонент → Физика → Rigidbody** (`rigidbody_basic`, now with its own menu entry) makes an object a dynamic body; an object without a collider gets a box fitted to its mesh in the same undo step. The `rigidbody_section` plugin edits **Масса**, **Гравитация** (gravity multiplier: 0 floats, negative falls up), **Затухание** (linear drag), **Угл. затух.** (angular drag), **Вращение** (spheres roll, boxes tumble), **Кинематик** (Is Kinematic: moved only by scripts), **Непрерывно** (continuous collision, spheres only) and **Замор. поз. / Замор. пов.** (frozen position and rotation axes); **Удалить компонент** keeps the collider. The collider sections edit **Триггер** and the physic material — **Трение** and **Упругость** (bounciness). A trigger never blocks movement and is drawn in amber in the Scene view. Scripts see contacts and trigger overlaps as `ctx.touching`, `ctx.entered`, `ctx.exited` and the optional `on_enter(ctx, other)` / `on_exit(ctx, other)` (see [scripting](scripting.md)). Settings are stored as `physics` on the body in the scene's rules; `project_session.add_rigidbody` / `remove_rigidbody` / `set_collider` are the agent commands.

Rendering components (Add Component › Рендеринг), one plugin each (see [rendering-components.md](rendering-components.md)): **Camera** (`camera_basic`: clear flags sky or colour, background, field of view, main camera; `add_camera` / `remove_camera`), **Light** (`light_basic`: `add_light` / `remove_light`), **Lens Flare** (`lens_flare_basic`, also under Эффекты) and, through `set_effect` / `add_effect` / `remove_effect`, `flare_layer`, `lod_group`, `light_anchor`, `light_probe_group`, `light_probe_proxy_volume`, `occlusion_area`, `occlusion_portal`, `reflection_probe`, `skybox`, `sorting_group`, `sprite_renderer`, `streaming_controller`, `decal_projector`, `canvas_renderer` and `text_mesh`.

Playables, Tilemap, UI Toolkit and Video components, one plugin each (see [media.md](media.md)): **Playable Director** (`playable_director`, `"Компонент/Playables"`: a timeline of activation, animation, audio and signal tracks edited in its section), **Tilemap** and **Tilemap Renderer** (`tilemap`, `tilemap_renderer`, `"Компонент/Tilemap"`: a palette and the Scene-view brush through `tilemap_brush`; adding either adds both), **UI Document** (`ui_document`, `"Компонент/UI Toolkit"`: a UXML document; **Создать документ** calls `create_ui_document`) and **Video Player** (`video_player`, `"Компонент/Видео"`), all through `set_effect` / `add_effect` / `remove_effect`.

Physics components (Unity's **Add Component › Physics**, here **Физика**), one plugin each with a `"Компонент/Физика"` entry (see [physics-components.md](physics-components.md)). Colliders replace the former single `collider_basic` plugin and its `collider_section` role (an intentional change: each collider is its own component, as in Unity): **Box Collider** (`box_collider`), **Sphere Collider** (`sphere_collider`), **Capsule Collider** (`capsule_collider`: radius, height, direction), **Mesh Collider** (`mesh_collider`: the mesh's triangles; convex on a Rigidbody) and **Terrain Collider** (`terrain_collider`), all through `add_collider` / `set_collider` / `fit_collider` / `remove_collider`, each showing only its own shape. **Fixed / Hinge / Spring / Character / Configurable Joint** (`fixed_joint`, `hinge_joint`, `spring_joint`, `character_joint`, `configurable_joint`), **Articulation Body** (`articulation_body`), **Constant Force** (`constant_force`), **Character Controller** (`character_controller`), **Wheel Collider** (`wheel_collider`) and **Cloth** (`cloth`) go through `add_physics` / `set_physics` / `remove_physics` and the `project_session.<kind>` contexts; joints and Constant Force add a Rigidbody when the object has none.

### Material files and the asset inspector (`asset_inspector`)

Materials are files (`.amat`, JSON `{version, material}`) like other assets. **Создать → Материал** in the Project window, **Новый материал** in the Material section or **Добавить компонент → Материал (новый файл)** create one (the last two in `Materials/` and assign it). Drag a `.amat` onto an object in the Hierarchy or the Scene to assign it. Selecting a resource in the Project window shows the `asset_section` plugin below its name: a material file is edited there directly (shader, colour, textures, metallic, roughness, emission) — the file is saved at once and every object using it changes; images show their size, sounds their length with **▶ Играть**, mesh manifests their vertex and triangle counts. The scene keeps a copy of each used file's definition (built games read it) and refreshes it when the scene is opened; undo and redo write the file back. Renaming or moving a file keeps its assignments; scene-embedded named materials still work and **Сохранить в файл** turns one into a file. Agent commands: `project_session.asset`, `create_material`, `export_material`, `preview_clip`, and `edit_material` / `assign_material` with a `.amat` path as the name.

### glTF import

Put a `.gltf` or `.glb` file into the asset folder (static meshes, PBR materials and textures; skins and animations are not imported here). Dragging it into the Scene or onto the Hierarchy imports it once and places it; selecting it in the Project window shows **Импортировать** in the asset inspector. An import writes meshes (`.obj`), textures and material manifests to a folder beside the model and `<name>.aprefab`, whose root (named after the file) holds the model's node hierarchy; later drags place that prefab again. The source file is never changed; to import again, delete the folder and the prefab. Mesh colours and PBR values come from the glTF materials. `project_session.import_model {path}` does the same for agents; `instantiate_prefab` also accepts a model path. `assets/Models/Cubes.gltf` is a small sample.

### Editing several objects

With several objects selected (Ctrl/Shift+click in the Hierarchy or the Scene), the Inspector shows **N объектов**, their Transform — a value that differs between them shows "—", and editing it sets that value on all of them — and only the component sections every selected object has. Section edits (collider, Rigidbody, light, sound, camera field of view, material, script) apply to all of them; **Добавить компонент всем** adds a collider, Rigidbody, Audio Source or material wherever it fits. Every Inspector edit, however many objects it changes, is one undo step. Section contexts carry `selection` (the ids an edit applies to); `project_session.set_transforms` sets many transforms at once. Widgets take `mixed` flags (`Ui::mixed`) to show differing values.

### Player Input (`player_input`)

**Файл → Настройки ввода** opens a window with the input actions stored in `ProjectSettings.json` in the asset root (defaults when the file is absent): input actions — an axis has − and + keys (−1…1), a button has its keys (0/1); up to eight keys or mouse buttons per action, Escape is reserved. Scripts read `ctx.input.<name>`, `ctx.pressed.<name>` and `ctx.released.<name>`; `move_x`/`move_z` also feed `ctx.input_x`/`ctx.input_z`. Play in the editor and built games use the same actions: the Game view maps them to keys while focused (no key restarts or pauses the game by itself; only games run without a build keep R and Space for that, unless they bind them). Settings cannot change during Play and are not part of scene undo. Agents use `project_session.project_settings` and `set_project_settings`.

### Build Settings (`build_settings`)

**Файл → Настройки Build** opens a window (Unity's Build Settings). **Игрок**: the product name (the built game's window title and executable name), window width and height, full screen. **Сборка** builds the game in the background: **Dev-сборка** (Development Build: an unoptimized player that compiles faster and runs slower), **Звук** (the player with Audio Sources) and **Запуск после** (start the game when the build is ready), stored under `build` in `ProjectSettings.json`. **Собрать** and **Собрать и запустить** show progress, the time taken and the executable, or the end of the build log on failure; **Открыть папку сборки** shows the package. Packages go to the engine's `builds` folder; the controls come from Player Input. Agents use `project_session.build_status`, `build {run}` and `open_build_folder`; a run starts only the player the builder just produced, without arguments, in its package folder.

### AI agent (`agent_chat`)

**Окно → ИИ-агент** is the chat of the built-in agent: any OpenAI-compatible model (local or HTTPS) sees the project and edits it through engine commands, one undo step per answer. The connection and tool execution are the native `agent` system; see [agent.md](agent.md).

### Profiler (`profiler`)

**Окно → Профайлер** charts the last 300 editor frames: frame time against the 60 FPS budget, average FPS and maxima, game simulation time (fixed ticks with scripts and physics) and ticks per frame, render statistics of the drawn view (Scene; Game while playing): draw calls, shadow draws, visible and submitted meshes, CPU culling and command encoding, the GPU pass when the adapter reports it, plus scene counts and particles alive. **Пауза** stops recording and **Очистить** drops the samples. The scene host records one plain struct per frame; JSON is made only when the panel reads `project_session.profiler` (`profiler_settings`, `clear_profiler`).

### Lights (`light_basic`)

Lights are objects, like cameras: **Directional Light** (the sun: the whole scene, with shadows), **Point Light** (all directions within a range) and **Spot Light** (a cone), created from **Добавить объект → Свет**, the Lighting window or `project_session.add_object`, or added to an empty object with **Добавить компонент → Рендеринг → Light** (`add_light`; a point light). A light shines along its object's −Z axis, so rotating the object (E) aims it; point and spot lights sit at the object's position. The `light_section` plugin edits type, colour, intensity, range, cone angle and sun shadows. The scene view shows a light icon with its colour and, when selected, the sun's rays, the point light's range or the spot cone. The renderer uses the first Directional Light and up to 8 point and spot lights; the others are marked "не используется". Once a scene has a light object, the legacy light rig is no longer used; scenes without light objects keep it.

### Settings → Plugins

The editor's plugin page lists the native system plugins (and why each must stay native), the plugin that provides each editor tool role, and then all WASM plugins with state, the reason a plugin was skipped or faulted, requested rights, an on/off switch, an **Разрешить** button for unapproved rights, toggles for extension panels and **Перезагрузить изменённые** for hot reload. Switching and approving edit `plugins/axiom-plugins.json` and take effect after a restart; hot reload applies immediately.

Graphs are drawn and edited by the host: nodes with input and output pins, bezier edges, panning, dragging and wiring. The plugin owns the model and receives `"<graph>:connect"`, `":disconnect"`, `":move"`, `":select"` and `":delete"` events (`ui::graph_action` parses them). One widget serves animator state machines, shader graphs and block programming. Agents can read the same tree and send the same events, or use the plugin's own commands. See `plugins/state_graph`.

## Editor tools

The editor compiles in only the system plugins that need native access: `ui` (window and event loop), `scene_view` (GPU), `project_session` (the project) and `builder` (file and process access for packaging). Every editor tool is a WASM plugin for one of the roles below, loaded from `plugins/`. A tab or section whose role has no active plugin shows which role to install. Settings → Plugins shows the provider of each role.

| Tool role | Replaces | Where | `ui_panel` context | Example |
| --- | --- | --- | --- | --- |
| `hierarchy_view` | hierarchy | Hierarchy tab | `project_session.nodes` | `hierarchy_tree` |
| `inspector_view` | inspector (with its sections) | Inspector tab | `project_session.inspect` | `inspector_basic` |
| `explorer_view` | explorer | Project window (Explorer tab) | `project_session.files` | `project_browser` |
| `prefab_section` | prefab instance | Inspector section | `project_session.prefab` | `prefab_basic` |
| `camera_section` | camera | Inspector section | `project_session.object` for the selected object | `camera_basic` |
| `light_section` | lights | Inspector section | `project_session.object` | `light_basic` |
| `audio_section` | audio sources | Inspector section | `project_session.audio` | `audio_basic` |
| `audio_effects_section` | audio filters, listener, reverb zones | Inspector section | `project_session.audio_effects` | `audio_effects` |
| `particles_section` | particle systems | Inspector section | `project_session.particles` | `particles_basic` |
| `halo_section` | halos | Inspector section | `project_session.halo` | `halo_basic` |
| `lens_flare_section` | lens flares | Inspector section | `project_session.lens_flare` | `lens_flare_basic` |
| `line_renderer_section` | line renderers | Inspector section | `project_session.line_renderer` | `line_renderer` |
| `trail_renderer_section` | trail renderers | Inspector section | `project_session.trail_renderer` | `trail_renderer` |
| `projector_section` | projectors | Inspector section | `project_session.projector` | `projector_basic` |
| `visual_effect_section` | Visual Effects | Inspector section | `project_session.visual_effect` | `visual_effect` |
| `event_system_section` | the Event System | Inspector section | `project_session.event_system` | `event_system` |
| `standalone_input_module_section` | the Standalone Input Module | Inspector section | `project_session.standalone_input_module` | `standalone_input_module` |
| `physics_raycaster_section` | physics raycasters | Inspector section | `project_session.physics_raycaster` | `physics_raycaster` |
| `graphic_raycaster_section` | graphic raycasters | Inspector section | `project_session.graphic_raycaster` | `graphic_raycaster` |
| `event_trigger_section` | event triggers | Inspector section | `project_session.event_trigger` | `event_trigger` |
| `player_input_section` | Player Inputs | Inspector section | `project_session.player_input` | `player_input_component` |
| `player_input_manager_section` | the Player Input Manager | Inspector section | `project_session.player_input_manager` | `player_input_manager` |
| `mesh_filter_section` | Mesh Filters | Inspector section | `project_session.mesh_filter` | `mesh_filter` |
| `mesh_renderer_section` | Mesh Renderers | Inspector section | `project_session.mesh_renderer` | `mesh_renderer` |
| `skinned_mesh_renderer_section` | Skinned Mesh Renderers | Inspector section | `project_session.skinned_mesh_renderer` | `skinned_mesh_renderer` |
| `nav_mesh_agent_section` | NavMesh Agents | Inspector section | `project_session.nav_mesh_agent` | `nav_mesh_agent` |
| `nav_mesh_obstacle_section` | NavMesh Obstacles | Inspector section | `project_session.nav_mesh_obstacle` | `nav_mesh_obstacle` |
| `off_mesh_link_section` | Off Mesh Links | Inspector section | `project_session.off_mesh_link` | `off_mesh_link` |
| `position_constraint_section` | Position Constraints | Inspector section | `project_session.position_constraint` | `position_constraint` |
| `rotation_constraint_section` | Rotation Constraints | Inspector section | `project_session.rotation_constraint` | `rotation_constraint` |
| `scale_constraint_section` | Scale Constraints | Inspector section | `project_session.scale_constraint` | `scale_constraint` |
| `parent_constraint_section` | Parent Constraints | Inspector section | `project_session.parent_constraint` | `parent_constraint` |
| `aim_constraint_section` | Aim Constraints | Inspector section | `project_session.aim_constraint` | `aim_constraint` |
| `look_at_constraint_section` | Look At Constraints | Inspector section | `project_session.look_at_constraint` | `look_at_constraint` |
| `animation_section` | legacy Animations | Inspector section | `project_session.animation` | `animation_legacy` |
| `billboard_renderer_section` | Billboard Renderers | Inspector section | `project_session.billboard_renderer` | `billboard_renderer` |
| `sprite_shape_renderer_section` | Sprite Shape Renderers | Inspector section | `project_session.sprite_shape_renderer` | `sprite_shape_renderer` |
| `sprite_mask_section` | Sprite Masks | Inspector section | `project_session.sprite_mask` | `sprite_mask` |
| `particle_system_force_field_section` | Particle System Force Fields | Inspector section | `project_session.particle_system_force_field` | `particle_system_force_field` |
| `wind_zone_section` | Wind Zones | Inspector section | `project_session.wind_zone` | `wind_zone` |
| `grid_section` | Grids | Inspector section | `project_session.grid` | `grid` |
| `volume_section` | Volumes | Inspector section | `project_session.volume` | `volume` |
| `terrain_section` | Terrains | Inspector section | `project_session.terrain` | `terrain` |
| `flare_layer_section` | Flare Layers | Inspector section | `project_session.flare_layer` | `flare_layer` |
| `lod_group_section` | LOD Groups | Inspector section | `project_session.lod_group` | `lod_group` |
| `light_anchor_section` | Light Anchors | Inspector section | `project_session.light_anchor` | `light_anchor` |
| `light_probe_group_section` | Light Probe Groups | Inspector section | `project_session.light_probe_group` | `light_probe_group` |
| `light_probe_proxy_volume_section` | Light Probe Proxy Volumes | Inspector section | `project_session.light_probe_proxy_volume` | `light_probe_proxy_volume` |
| `occlusion_area_section` | Occlusion Areas | Inspector section | `project_session.occlusion_area` | `occlusion_area` |
| `occlusion_portal_section` | Occlusion Portals | Inspector section | `project_session.occlusion_portal` | `occlusion_portal` |
| `reflection_probe_section` | Reflection Probes | Inspector section | `project_session.reflection_probe` | `reflection_probe` |
| `skybox_section` | Skyboxes | Inspector section | `project_session.skybox` | `skybox` |
| `sorting_group_section` | Sorting Groups | Inspector section | `project_session.sorting_group` | `sorting_group` |
| `sprite_renderer_section` | Sprite Renderers | Inspector section | `project_session.sprite_renderer` | `sprite_renderer` |
| `streaming_controller_section` | Streaming Controllers | Inspector section | `project_session.streaming_controller` | `streaming_controller` |
| `decal_projector_section` | URP Decal Projectors | Inspector section | `project_session.decal_projector` | `decal_projector` |
| `canvas_renderer_section` | Canvas Renderers | Inspector section | `project_session.canvas_renderer` | `canvas_renderer` |
| `text_mesh_section` | Text Meshes | Inspector section | `project_session.text_mesh` | `text_mesh` |
| `tilemap_section` | Tilemaps | Inspector section | `project_session.tilemap` | `tilemap` |
| `tilemap_renderer_section` | Tilemap Renderers | Inspector section | `project_session.tilemap_renderer` | `tilemap_renderer` |
| `video_player_section` | Video Players | Inspector section | `project_session.video_player` | `video_player` |
| `playable_director_section` | Playable Directors | Inspector section | `project_session.playable_director` | `playable_director` |
| `ui_document_section` | UI Documents | Inspector section | `project_session.ui_document` | `ui_document` |
| `rect_transform_section` | Rect Transforms | Inspector section | `project_session.rect_transform` | `rect_transform` |
| `canvas_section` | canvases | Inspector section | `project_session.canvas` | `canvas_basic` |
| `canvas_scaler_section` | Canvas Scalers | Inspector section | `project_session.canvas_scaler` | `canvas_scaler` |
| `canvas_group_section` | Canvas Groups | Inspector section | `project_session.canvas_group` | `canvas_group` |
| `horizontal_layout_group_section` | Horizontal Layout Groups | Inspector section | `project_session.horizontal_layout_group` | `horizontal_layout_group` |
| `vertical_layout_group_section` | Vertical Layout Groups | Inspector section | `project_session.vertical_layout_group` | `vertical_layout_group` |
| `grid_layout_group_section` | Grid Layout Groups | Inspector section | `project_session.grid_layout_group` | `grid_layout_group` |
| `layout_element_section` | Layout Elements | Inspector section | `project_session.layout_element` | `layout_element` |
| `content_size_fitter_section` | Content Size Fitters | Inspector section | `project_session.content_size_fitter` | `content_size_fitter` |
| `aspect_ratio_fitter_section` | Aspect Ratio Fitters | Inspector section | `project_session.aspect_ratio_fitter` | `aspect_ratio_fitter` |
| `animator_section` | animators | Inspector section | `project_session.animator` | `animator_basic` |
| `object_catalog_view` | Add Object window | window (while open) | `project_session.add_object_target` | `object_catalog` |
| `box_collider_section` | Box Colliders | Inspector section | `project_session.object` | `box_collider` |
| `sphere_collider_section` | Sphere Colliders | Inspector section | `project_session.object` | `sphere_collider` |
| `capsule_collider_section` | Capsule Colliders | Inspector section | `project_session.object` | `capsule_collider` |
| `mesh_collider_section` | Mesh Colliders | Inspector section | `project_session.object` | `mesh_collider` |
| `terrain_collider_section` | Terrain Colliders | Inspector section | `project_session.object` | `terrain_collider` |
| `fixed_joint_section` | Fixed Joints | Inspector section | `project_session.fixed_joint` | `fixed_joint` |
| `hinge_joint_section` | Hinge Joints | Inspector section | `project_session.hinge_joint` | `hinge_joint` |
| `spring_joint_section` | Spring Joints | Inspector section | `project_session.spring_joint` | `spring_joint` |
| `character_joint_section` | Character Joints | Inspector section | `project_session.character_joint` | `character_joint` |
| `configurable_joint_section` | Configurable Joints | Inspector section | `project_session.configurable_joint` | `configurable_joint` |
| `articulation_body_section` | Articulation Bodies | Inspector section | `project_session.articulation_body` | `articulation_body` |
| `constant_force_section` | Constant Forces | Inspector section | `project_session.constant_force` | `constant_force` |
| `character_controller_section` | Character Controllers | Inspector section | `project_session.character_controller` | `character_controller` |
| `wheel_collider_section` | Wheel Colliders | Inspector section | `project_session.wheel_collider` | `wheel_collider` |
| `cloth_section` | Cloths | Inspector section | `project_session.cloth` | `cloth` |
| `rigidbody_section` | rigidbodies | Inspector section | `project_session.object` | `rigidbody_basic` |
| `script_section` | scripts | Inspector section | `project_session.script` | `script_basic` |
| `material_section` | materials | Inspector section | `project_session.material` | `material_basic` |
| `asset_section` | selected resource | Inspector section for files | `project_session.asset` | `asset_inspector` |
| `console_view` | console | Console tab | `project_session.console` | `console_basic` |

Contracts are in `contracts/<role>.v1.json`. The Inspector tab is the `inspector_view` provider followed by the section providers for the selected object; section providers show their own add actions (for example, add a collider or create a script).

The editor calls `ui_panel` with `{"panel": ..., "context": <context command result>}` before each frame, because read commands cannot query the engine themselves. Edits go through `ui_event`, where the plugin calls engine commands allowed by its capabilities.

### Project commands (`project_session.*`)

| Command | Access | Purpose |
| --- | --- | --- |
| `nodes` | read | objects in document order (id, name, parent, camera, asset), selection, generation/revision guards |
| `object` | read | one object: name, parent, transform, camera, collider, script, material, material names |
| `scene` | read | the scene without its objects: `{scene, dirty, count}` |
| `inspect` | read | `{object, multi, file}` for the current selection; `multi {count, objects, mixed}` lists the first few of more than 500 objects |
| `files` | read | resources under the asset root `{root, entries: [{path, dir, size, kind}], truncated, selected, scene, dirty}`; cached for 1.5 s and refreshed after file operations |
| `select` | write | `{"id": n}` or `{"id": null}`; optional `mode`: `replace` (default), `toggle` (Ctrl+click) or `add` (Shift+click) |
| `select_many` / `selection` | write / read | select several objects (`{ids, mode?}`, the last is the primary); read `{ids, primary}` |
| `select_all` | write | select every object; returns how many |
| `edit_selected` | write | the transforms of all selected objects in one undo step: `{field, axis, value, keep_proportions?}` or `{reset: true}` |
| `copy_objects` | read | clip of objects (default: the selection) with children and components |
| `paste_objects` | write | `{clip, parent?}`: omitted pastes next to the originals, `null` at the scene root and an id under that object (world positions kept); returns `{ids}`, which become the selection |
| `duplicate` | write | `{ids?}` (default: the selection) next to the originals; returns `{ids}` |
| `lighting` / `set_lighting` | read / write | sun `directional {direction, color, intensity}`, `environment {enabled, intensity, rotation_degrees, occlusion, reflections: off/low/medium/high, source: sky/studio}`, `post {enabled, bloom, exposure_ev, threshold, strength}`, `shadows`, `local_lights`, `normal_mapping`; validated and undoable |
| `select_file` | write | `{"path"}` of a file or folder relative to the asset root |
| `rename` | write | `{"id", "name"}` |
| `set_transform` | write | `{"id", "transform": {translation, rotation (radians), scale: [x, y, z] (or one number)}}` |
| `reparent` | write | `{"id", "parent", "generation"?, "revision"?}`; keeps world transform; stale guards are rejected |
| `edit_camera` | write | `{"id", "settings": {"fov_degrees"}, "main"}` |
| `add_object` | write | `{"type", "parent"?}` creates and selects an object: `empty`, `camera`, `directional_light`, `point_light`, `spot_light`, `audio_source`, `particle_system`, `cube`, `sphere`, `cylinder`, `capsule`, `plane`, `quad`, `circle`; returns `{id}` |
| `add_object_target` | read | the open Add Object window: `{open, parent, parent_name, generation}` |
| `close_add_object` | write | closes the Add Object window |
| `edit_light` | write | `{"id", "settings": {kind, color, intensity, range, spot_angle, shadows, shadow_distance}}`; `object` returns `light: {settings, ignored}` and `nodes` the light `kind` |
| `prefab` | read | Prefab section context: `{id, instance: {root, path, is_root, exists, modified}}` |
| `create_prefab` / `instantiate_prefab` | write | save an object as `.aprefab` (`{id, folder?}`, default `Prefabs/`) and link it; place an instance (`{path, parent?, at?}`) |
| `apply_prefab` / `revert_prefab` / `unpack_prefab` | write | write an instance to its file and update the other instances; restore it from the file; make it ordinary objects |
| `audio` | read | Audio section context: `{id, source, clips, previewing, playing}` |
| `add_audio` / `set_audio` / `remove_audio` | write | add an Audio Source (`{id, clip?}`), replace its settings `{clip, volume, pitch, loop, play_on_start, spatial, range}` or remove it; undoable |
| `preview_audio` | write | `{id}` plays the object's clip in the editor, `{id: null}` stops |
| `lighting_overview` | read | the Lighting window's context: `{settings, lights: [{id, name, kind, intensity, ignored, selected}], from_objects}` |
| `set_collider` / `remove_collider` | write | collider spec or removal with optional guards |
| `set_script` | write | `{"id", "path"}`; the Rhai source is validated |
| `new_material` / `assign_material` / `edit_material` | write | material library edits |
| `script` / `material` | read | section contexts: script path, source and available scripts; material, definition and resources |
| `create_script` / `attach_script` / `write_script` | write | new script from the template, attach existing, save with a check that the file still matches `original` |
| `add_collider` / `fit_collider` | write | add a fitted box or sphere collider; refit to the mesh |
| `request_add` | write | opens the object catalog, optionally under `parent` |
| `request_delete` | write | `{id}`, `{ids}` or nothing (the selection); opens the usual delete confirmation; nothing is deleted without the person |
| `create_folder` / `create_file` | write | `{parent, name, unique}`; templates `script` (.rhai), `scene` (empty .ascene) and `text`; return `{path}` |
| `rename_file` / `move_file` / `duplicate_file` | write | rename (`name` with extension), move (`to` folder, `""` = root), copy as "name 1"; references of the open scene (scripts, meshes, textures, shaders) follow, and a change that would break the scene is undone |
| `request_delete_file` | write | the editor asks for confirmation; files used by the open scene and the open scene itself are refused |
| `request_open` | write | open a scene file; the editor asks first when the current scene has unsaved changes. Returns `{opened: false}`: the scene opens after the call, with `waiting` when the user is asked |
| `reveal` / `open_external` | write | show in the OS file manager; open scripts, shaders, images, models, audio, data and text with the default application (never executables) |
| `refresh_files` | write | rescan the asset root now |
| `save` | write | save the open scene over its file (refused while playing or without a path) |
| `console` | read | `{entries: [{seq, level, source, text, path, line, time}], counts, playing, clear_on_play}`; script output, errors and editor messages, newest last, at most 1000 |
| `clear_console` / `console_settings` | write | clear the console; `{clear_on_play}` |
| `log` | write | `{level?, text, path?, line?}` adds a line from a plugin or agent |
| `undo` / `redo` | write | step through project history (whole gizmo drags are one step); return `{changed, can_undo, can_redo}`. File operations clear the history because older states refer to the old paths |

The same commands are available to agents through the editor's live control and to any plugin with matching `call:` capabilities.

### Tree widget

Buttons take a tooltip with `.with_hint(text)` (on text inputs it is the placeholder).

`Ui::Tree` is drawn by the host like graphs: rows with depth, icons, expand arrows, selection, drag-and-drop onto rows or an optional root zone, and a context menu. A tree that sets `selection` (all selected row ids; `selected` is the primary) supports multi-selection: Ctrl+click sends `":extend"` with `{id, range: false}` and Shift+click `{id, range: true}`. The Hierarchy (`hierarchy_tree`) toggles with Ctrl, selects the visible range with Shift and deletes the whole selection. Events: `"<tree>:select"`, `":toggle"`, `":move"` (`{id, parent}`), `":drop"` (`{id, source, item}`, see below), `":menu"` (`{action, id}`), `":delete"`, `":filter"` (`{text}`) and `":rename"` (`{id, name}`); parse with `ui::tree_action`. A tree with `opens` gets `open` for a double click (the Hierarchy frames the object with `project_session.frame_object`); without it a double click folds the row like its arrow, as it always did. Files dragged from the system onto the window are handled by the editor alone (`authoring::bring`): a plugin only says which project folder its grid shows (`Assets::folder`) or that its rows are folders (`Tree::folders`), and never sees the outside paths.

Optional parts, as in Unity's Hierarchy: `header` draws a scene row (bold, `header_icon`, a ⋮ menu of the empty-area menu entries); with `root` it is the drop zone that moves items to the root and shows the `root` text while an item is dragged. `filter` adds a «+» button (the empty-area entries) and a search field whose edits arrive as `filter` events; the plugin filters its rows. `rename: true` lets F2 and «Переименовать» edit a row's label in place. `TreeRow::accent()` draws a row in Unity's prefab blue, `TreeRow::dim()` a pale one (an object that is switched off). `objects: true` says that the row ids are scene objects: the host then draws the project's selection and changes it on clicks itself (no `select` and `extend` events), so selecting in a scene of a thousand objects does not render the panel again; ask `project_session.selection` when an event needs it. `scene: {collapsed: [ids]}` goes further: `rows` stays empty and the host lists the objects of the open scene itself, children under their parents or those matching `filter`, so a scene of any size costs the plugin nothing (`hierarchy_tree` names `project_session.scene` as its panel's context instead of `project_session.nodes`). With `header` or `filter` the tree fills its tab and only the rows scroll, so the scene row (the drop-to-root zone) and the search stay pinned on top; `empty` is the text shown when there are no rows (for example «Ничего не найдено» while searching). The Hierarchy (`hierarchy_tree`) shows the open scene's name (with `*` while unsaved), lists matching objects flat while searching, renames in place and draws prefab instances and their children blue.

### Inspector (Unity-style)

The Inspector is composed from plugins: `inspector_view` draws the object header (icon, name, ⋮ menu), the **Transform** component, a `slot` named `inspector.components` and **Добавить компонент**, a Unity-style popup (`Ui::component_menu(text, groups, items)`): a search field and category pages — Аудио, Эффекты, События, Ввод, Макет, Меш, Разное, Навигация, Физика, Playables, Рендеринг, Скрипты, Tilemap, UI Toolkit, UI, Видео; a category without components says so. The list keeps a fixed height of about 18 rows and opens above the button when there is more room there. Items are put on a page with `MenuItem::group`. Other plugins add entries with `MenuEntry::new("Компонент/<category>", title, action)` in `describe()`: they are listed on that page (not in the top menu) and choosing one sends the plugin's `menu` command with `{action}` (the selected objects are in the session). The host draws the component sections (`camera_section`, `collider_section`, `script_section`, `material_section`) inside the slot, each as a `component` block with its own ⋮ menu (remove the component, fit the collider to the mesh, open the script in the OS editor, show it in the Project window, detach or create a material). A section with no component on the object renders nothing. Removing a component is undoable (Ctrl+Z). An inspector without the slot gets the sections below it.

### Asset browser widget

`Ui::Assets` is a grid (adjustable tile size) or list of items with icons by kind (folder, scene, script, shader, image, model, audio, data, text, file), image previews decoded by the host off the UI thread, selection, inline rename (F2, or the plugin's `renaming` right after creating an item), arrow-key navigation, Enter, Delete, Ctrl+D, drag and drop onto folder items, a context menu with "Копировать путь" and a footer line. Events: `"<id>:select"`, `":open"`, `":menu"`, `":move"` (`{id, to}`), `":drop"`, `":delete"`, `":rename"` (`{id, name}`), `":rename_cancel"` and `":duplicate"`; parse with `ui::assets_action`.

Drag and drop between widgets: dropping on the same widget is a move. Items of another widget of the same plugin are accepted when the target lists that widget id in `accept` (`drop` event with `source` and `item`). Items with an `asset` path can be dropped onto widgets of **any** plugin that accept `"asset"` — the Hierarchy accepts `.rhai` scripts from the Project window and attaches them to the object.

### Project window (`project_browser`)

A Unity-style Project window: folder tree and an asset grid or list side by side with a draggable divider, breadcrumbs and back/forward/up history, live search across all folders with a type filter, **➕ Создать** (folder, script, scene, text file) with inline naming, rename, drag files and folders onto folders in the grid or tree, duplicate, delete with confirmation, double-click to open folders and scenes (other files open in the OS application), show in the OS file manager, and the selected path in the footer. The Inspector shows the selected file: kind, size, where the open scene uses it, an image preview or the text of small text files.

## Agent workflow

1. `axiom plugin new <dir> <id>` and write the plugin.
2. `cargo test` in the plugin crate (native, with `host::mock`).
3. `axiom plugin build <dir> plugins`.
4. A person runs `axiom plugin approve plugins <id>` if capabilities are requested.
5. `axiom plugin check plugins/<id>` runs the contract tests.
6. In a running session: `wasm.reload_changed`, then use the new commands; `wasm.plugins` and `wasm.logs` explain failures.

## Lists of any length

A scene holds up to 100,000 objects, more than a plugin can go through in one call (fuel, 1 MiB a message). So the host lists them itself:

- `Ui::select(…).of_objects(except)` offers, after the select's own options, every object of the scene (`.of_children(id)`: those under one), with a search field and only the rows in sight drawn. The choice is sent as `"Name (id)"`; `value` is written so too, and the host shows the object's present name.
- While a section is drawn or handles an event, `objects` and `functions` in its context hold only the objects its settings name. Commands called from elsewhere (an agent, `--control-stdio`) get all of them.
- `Tree::scene` lets the host make the rows of a tree of objects.

Any select with more than 12 options has the search field.

## Limitations

- Plugins cannot register typed native services or run inside frame-critical native systems; their lifecycle hooks are per-frame JSON-free calls but still cross the sandbox boundary.
- No Component Model / WIT yet; ABI 1 is a small core-wasm JSON protocol. Revisions are explicit; an ABI change gets a new number.
- wasmi is an interpreter: correct and portable, slower than a JIT. A wasmtime backend can sit behind the same ABI if measurements require it.
- Fuel bounds work per call, not wall time. The host does not limit total CPU per frame.
- Native role providers in hosts built with `Engine::add` are not replaceable by WASM; replacement applies to namespaces nobody native provides.

## How often panels are drawn

Plugins run in an interpreter, so the editor asks them only when the answer can differ:

- a panel's tree is kept while its context and the plugin's own state are the same. `ui_panel` is a read command without engine access: build the tree from the context and the plugin's fields only, and change those fields in `ui_event`, commands or hooks, not while drawing;
- an Inspector section is not asked about an object that lacks its component;
- while the scene changes every frame (a gizmo drag, a running game) a panel is redrawn at most every 80 ms, and all of them share about 3 ms of a frame. The panel whose event just ran is redrawn at once;
- `on_frame` and `on_fixed` cost nothing unless a plugin implements them (its default answer tells the host not to call again). Plugins built before this keep being called: rebuild them with `axiom plugin build-all plugins`.

`frame_cost`, an ignored test in `axiom-editor`, prints what a frame spends on panels.
