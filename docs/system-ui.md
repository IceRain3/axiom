# Editor host and system UI

## Current structure

The editor (`cargo run -p axiom-editor --features desktop --release`) composes only the native **system** plugins that need native access: `ui` (window, menus, dialogs, docking), `scene_view` (GPU viewport, picking, gizmos), `project_session` (the authoritative project) and `builder` (packages a standalone game). The Hierarchy, Inspector (with its Camera, Collider, Script and Material sections), Project Explorer and Console tabs are drawn from sandboxed WASM plugins in `plugins/` for the roles listed in [wasm-plugins.md](wasm-plugins.md); a tab without a plugin explains which role to install. **Файл → Настройки → Плагины** shows system plugins, the provider of every tool role and all WASM plugins with their state, rights, switches and hot reload. `--control-stdio` lets an agent drive the running editor (see [architecture.md](architecture.md)).

## Scene View

Unity-style editing of the open scene:

| Action | Input |
| --- | --- |
| Tools: Hand, Move, Rotate, Scale | toolbar or **Q W E R** (pointer over the view) |
| Select / deselect | left click on an object / on empty space; right click opens the object menu |
| Multi-select | **Ctrl**+click toggles an object, **Shift**+click adds it; every selected object is outlined, and the gizmo of the last one moves, rotates or scales them all together |
| Number fields | type `1,7` or `1.7`, `,7`, and arithmetic such as `1-0,5` or `2*(3+1)`; drag to change |
| Hierarchy | Compact 18 px rows (also in the Project tree); the scene row on top (name, `*` while unsaved, ⋮ menu) — drag an object onto it to move it to the scene root; **+** and the search field above it (matching objects listed flat); **F2** or **ПКМ → Переименовать** renames in place; prefab instances and their children are blue; the search and scene row stay pinned while the list scrolls |
| Add a component | An object may have any component several times (up to 64 repeats per object), each with its own section, except the ones that describe the object as a whole: see [More than one component of a kind](#more-than-one-component-of-a-kind). **Добавить компонент** in the Inspector opens a popup with search and categories (Аудио, Эффекты, События, Ввод, Макет, Меш, Разное, Навигация, Физика, Playables, Рендеринг, Скрипты, Tilemap, UI Toolkit, UI, Видео); empty categories say so. Every component is listed with its Inspector icon. **Новый скрипт…** (at the end of the category list and on top of **Скрипты**) asks for a name, then creates `Scripts/<name>.rhai` from the template and adds it as another script component (Enter or **Создать и добавить**); **Скрипты** also lists the project's scripts with how many objects use each (×N): the starred ones first (**Избранное**, click the star at the right of a script), then the last 5 added (**Недавние**), then all of them under their folders or, after clicking **Сортировка**, by use count. Stars, recent scripts and the sort order are kept per project for each user (`scripts.json` next to `editor.json`), not in the project; agents use `project_session.set_script_favorite` and `set_script_sort`. An object may hold any number of scripts (up to 32), the same one several times too; each is its own component in the Inspector (see [scripting.md](scripting.md)). Аудио has Audio Source, the Chorus/Distortion/Echo/High Pass/Low Pass/Reverb filters, Audio Listener and Audio Reverb Zone (the `audio_effects` plugin); Эффекты has Halo, Lens Flare, Line Renderer, Particle System, Projector, Trail Renderer and Visual Effect (one plugin each). События has Event System, Standalone Input Module, Physics Raycaster, Graphic Raycaster and Event Trigger (one plugin each). Ввод has Player Input and Player Input Manager (one plugin each). Меш has Mesh Filter, Mesh Renderer and Skinned Mesh Renderer, Навигация has NavMesh Agent, NavMesh Obstacle and Off Mesh Link (one plugin each). Разное has Aim / Look At / Parent / Position / Rotation / Scale Constraint, Animation, Animator, Billboard Renderer, Grid, Particle System Force Field, Sprite Mask, Sprite Shape Renderer, Terrain, Volume and Wind Zone (one plugin each). Физика has Articulation Body, Box Collider, Capsule Collider, Character Controller, Character Joint, Cloth, Configurable Joint, Constant Force, Fixed Joint, Hinge Joint, Mesh Collider, Rigidbody, Sphere Collider, Spring Joint, Terrain Collider and Wheel Collider (one plugin each). Макет has Aspect Ratio Fitter, Canvas, Canvas Group, Canvas Scaler, Content Size Fitter, Grid / Horizontal / Vertical Layout Group, Layout Element and Rect Transform (one plugin each). Playables has Playable Director, Tilemap has Tilemap and Tilemap Renderer, UI Toolkit has UI Document and Видео has Video Player (one plugin each; see [media.md](media.md)). UI has Button, Dropdown, Image, Input Field, Mask, Outline, Position As UV1, Raw Image, Rect Mask 2D, Scroll Rect, Scrollbar, Selectable, Shadow, Slider, Text, Toggle and Toggle Group (one plugin each; see [ui-controls.md](ui-controls.md)). Рендеринг has Camera, Canvas Renderer, Flare Layer, LOD Group, Lens Flare, Light, Light Anchor, Light Probe Group, Light Probe Proxy Volume, Occlusion Area, Occlusion Portal, Reflection Probe, Skybox, Sorting Group, Sprite Renderer, Streaming Controller and URP Decal Projector (one plugin each; Camera and Light go on empty objects; see [rendering-components.md](rendering-components.md)); the Game view draws the Canvas UI (also while stopped) and outlines the screen-space UI rectangles (the selected ones in orange). The list is about 18 rows high and opens upwards near the bottom of the screen |
| Add an object | **ПКМ → Добавить объект** (or **+**) in the Scene or Hierarchy: a window with categories (Пустой, 3D, 2D, Свет, Аудио, Эффекты, Камера, UI — Event System), icon cards and search; click creates, Esc closes. The window's content is the `object_catalog` WASM plugin (`object_catalog_view` role); without it the built-in catalog is shown (Enter creates the first match there) |
| Duplicate / copy / paste | **Ctrl+D**, **Ctrl+C**, **Ctrl+X**, **Ctrl+V**, **Ctrl+Shift+V** (as child), **Ctrl+A** — from the `edit_tools` WASM plugin |
| Move | drag an axis arrow, a plane square (two axes) or the centre ring (screen plane) |
| Rotate | drag an axis ring or the outer view ring; the far half of a ring is dimmed |
| Scale | drag an axis cube to stretch that axis, or the centre cube to scale all three. Dragging an axis through the centre, or typing a negative value, mirrors it. In the Inspector, **Масштаб** has X, Y and Z fields; the checkbox before them (Unity's Constrain Proportions) changes all three by the same factor when one is edited, and is remembered |
| Snapping | **Привязка** toggle, or hold **Ctrl** while dragging: 0.25 units, 15°, 0.1 |
| Gizmo axes | **🌐 Global / Local** or **X** |
| Look around / fly | hold the right button and move; **W A S D**, **Q E** down/up, **Shift** faster |
| Orbit / zoom | **Alt** + left drag / **Alt** + right drag or the wheel |
| Pan | middle drag, or left drag with the Hand tool |
| Frame selection | **F**; **Home** resets the view |
| Look along an axis | click an axis end of the indicator in the top-right corner |
| Undo / redo | **Ctrl+Z**, **Ctrl+Y** or **Ctrl+Shift+Z**, or **Правка**; a whole gizmo drag is one step |

Moves are applied in the parent's space, so children keep their hierarchy. While dragging, the Inspector shows live values and a readout follows the pointer. Transform edits rebuild only the instances in the view; meshes and materials are uploaded again only when they change. Agents use `project_session.set_transform`, `undo` and `redo`.

## Main menu

Unity's menu bar, with each item's shortcut shown to its right (as in Office):

| Menu | Items |
| --- | --- |
| **Файл** | **Новый проект…** (Ctrl+Shift+N), **Открыть проект…** (Ctrl+O), **Сохранить** (Ctrl+S, the open scene), **Сохранить проект как…** (Ctrl+Shift+S) — then **Настройки** (Ctrl+,: theme, zoom, plugins), **Настройки Player Input** (the `player_input` window: input actions), **Настройки Build** (the `build_settings` window: product name, player window, Build / Build and Run) — both open in their own window like Настройки and are not listed in **Окно** |
| **Правка** | **Отменить** (Ctrl+Z), **Повторить** (Ctrl+Y), plugin entries (Duplicate, Copy, Cut, Paste, Select All, prefabs…), **Играть / Пауза / Шаг** (Ctrl+P, Ctrl+Shift+P, Ctrl+Alt+P) |
| **Окно** | Scene (Ctrl+1), Game (Ctrl+2), Inspector (Ctrl+3), Hierarchy (Ctrl+4), Project (Ctrl+5), Console (Ctrl+Shift+C), then every plugin tab by name and plugin «Окно» entries; new plugin tabs appear here automatically (window panels such as Player Input do not) |
| **Помощь** | AXIOM version and the GitHub link |

Plugins may add items to **Файл**, **Правка** and **Окно**, or menus of their own, with `MenuEntry::new(menu, label, action).shortcut(…)`.

A **project** is a folder whose `assets/` subfolder is the resource root (a folder without `assets/` is its own root). New, Open and Save Project As use the system's dialogs (Explorer on Windows, panels on macOS, the desktop portal or zenity on Linux), owned by the editor window so they open on top of it; a never-saved scene is named in a save dialog too (inside the project):

- **Новый проект** asks for a location and a name in a save dialog and creates that folder (it must be new or empty), makes `assets/` with Scenes, Models, Materials, Scripts, Audio and Prefabs, default Project Settings named after the folder and `Scenes/Main.ascene` with a Main Camera and a Directional Light, and opens it.
- **Открыть проект** opens the folder's last scene, else `Scenes/Main.ascene`, else its first `.ascene`, else an empty unsaved scene. With unsaved changes it first asks «Сохранить изменения?»: **Да** saves (naming a never-saved scene) and goes on, **Нет** goes on without saving, **Отмена** stays. **Новый проект** asks the same.
- **Сохранить проект как** asks for a location and a name the same way, copies the resources to that new folder, saves the open scene there (at the same path, or `Scenes/Main.ascene` if it was never saved) and continues in the copy.
- The editor remembers the last 10 projects and the scene open in each (`editor.json` in `%APPDATA%\axiom` or `~/.config/axiom`, or `AXIOM_EDITOR_CONFIG`) and starts in the last one; without it, in `./assets`. The window title shows the project and the scene.

## Preferences

**Файл › Настройки › Общие** has the language (Russian or English, applied at once), the theme and the scale. They are kept in `interface.json` next to `editor.json`. In Russian, component names are translated too: the tooltip of a component's header shows Unity's name and Add Component's search finds both. New objects are named in the editor's language; names of files, objects and script fields are never translated. This document uses the names of the English editor. See [languages](wasm-plugins.md#languages).

## Saving, Play mode and Console

| Action | Input |
| --- | --- |
| Save the scene | **Ctrl+S** or **Файл → Сохранить**; a never-saved scene asks for a name |
| Play / Stop | **▶** in the menu bar or **Ctrl+P** |
| Pause / Step one frame | **⏸** / **⏭**, or **Ctrl+Shift+P** / **Ctrl+Alt+P** |
| Show a tab | **Окно** menu or its shortcut |

- The window title shows the project, the scene name and `*` while there are unsaved changes. Closing the window with unsaved changes asks in a system dialog owned by the editor window (**Да** saves — a never-saved scene is named first — and quits, **Нет** quits without saving, **Отмена** stays). System dialogs run without freezing the editor, which shows «Ответьте в системном окне» until they are answered; opening another scene asks **Сохранить / Не сохранять / Отмена**. Saving writes a temporary file next to the scene and replaces it, so a failed save never leaves a half-written file.
- The **Game** tab (next to Scene) shows the game through the main camera (or the project's default view); the camera follows its object and parents while playing. Play switches to it and gives it input; **Esc** releases input. Saving is refused while playing.
- Scene and Game are separate views rendered into textures on one GPU device: put them side by side and the Scene view stays a free editor camera over the running game (navigation, selection and the move/rotate/scale gizmo, which moves the running object; tool shortcuts stay off so keys reach the game). The game advances once per editor frame whichever tabs are visible.
- Every tab — Scene, Game, Hierarchy, Inspector, Project, Console — can live in its own OS window: drag its tab out of the editor or use **Открыть в отдельном окне** in the tab's context menu; drag the window's title strip back into the editor or close the window to dock it again. **Окно** brings a detached tab's window to the front.
- The head of the Inspector has the object's switch (off: it is not in the game until a script sets `active`; pale in the Hierarchy), its name and its **tag** (`ctx.find_tag`). Commands: `project_session.set_active`, `set_tag`.
- While playing, the Inspector's Transform shows where the running game has the selected objects, and editing it (or dragging the gizmo) moves them in the game: physics bodies are teleported and keep their velocity, scripts read the new place and children follow. Animation, NavMesh Agents and constraints that drive an object still override it. Other component edits are not all applied to the running game yet: physics, script and UI settings take effect on the next Play.
- Like Unity, edits made during play are reverted on Stop. The revert is one undo step, so **Ctrl+Z** brings the edits back.
- The **Console** tab collects `print()` and `debug()` from Rhai scripts (with script path and line), script errors (play stops and the console opens) and editor messages; the status bar shows the newest line. The console keeps the last 1000 lines and is cleared when Play starts unless **Очищать при запуске** is off. The tab is drawn by the `console_view` WASM plugin (`console_basic`): level filters with counts, search, **Свернуть** (collapse identical lines), details of the selected line, and a double click opens the script.
- Agents use `project_session.save`, `console`, `clear_console`, `console_settings` and `log`; the editor's play controls are menu and keyboard actions.
- Plugins add menu items with shortcuts (the **Правка** entries come from `edit_tools`) and extension tabs listed in **Окно** (**Освещение** comes from `lighting_basic` and opens beside the Inspector; window panels such as **Настройки Player Input** from `player_input` open from **Файл** in their own window). Lights are objects (Directional, Point, Spot Light) with a Light component edited by `light_basic`; sounds are Audio Source components edited by `audio_basic` and play in Play mode. Removing a plugin removes its entries and tab.

The sections below are the history of earlier increments; native hierarchy, inspector, explorer and component tools described there were replaced by WASM plugins.


Launch the default authoring application:

```powershell
cargo run --locked -p axiom-editor --features desktop --release
```

The window is intentionally empty except for a menu and status bar. File contains Open Project, Save Project and Settings (Russian labels). About contains the AXIOM version and a clickable repository link. Open and Save use the operating system file dialogs (revised in v0.77.1). Open uses the current resource root, and offers a native folder picker if a readable snapshot fails validation. The default filter accepts .ascene and legacy .axiom.json files. A project is loaded and its assets validated before the active session is replaced. Save writes a new .ascene snapshot through Project::save_new; it refuses to overwrite an existing file. An empty initial project can be saved and reopened. Settings applies a light/dark theme and UI zoom for the current process only; no settings file is written. The browser link uses the fixed repository URL and the OS application association.

## Native role contract

The authoring host requires project_session revision 1 and ui revision 1. The project provider registers ProjectSession, with one authoritative axiom-project::Project, resource root and optional saved file path. The default UI is a genuine Provider named ui, implementation system_ui, revision 1. It registers UiDriver, a trusted Rust run function. The host can pass a compatible Provider to shell::build or shell::run instead of the default; the same ProjectSession remains registered. Composition rejects incompatible revisions or missing dependencies. A provider with no UiDriver fails before startup. The authoring host starts and shuts down Application; the selected driver owns the OS event loop, and the default advances the Application on redraw. It uses the existing wgpu surface lifecycle via WindowSurface, with no 3D renderer or demo scene. Surface recovery and minimized windows do not consume pending UI textures. No editor features are included in standalone game dependencies.

No viewport, hierarchy, inspector, animator, asset browser panel, plugin-manager GUI, runtime dynamic loading, external code execution or new language runtime in this milestone. Project and provider tests run without opening a device. Physical window appearance, OS browser launch and interaction require maintainer verification. Core hardware acceptance remains open by explicit maintainer decision.

## Plugin settings (v0.72)

The Settings window has General and Plugins navigation on the left. The Plugins page lists the actual host-declared inventory, including disabled optional providers. The default shell ships only the required ui and project_session roles. Their switches are on and disabled; replacing a required role does not make it optional. The displayed implementation identity and version come from RoleInfo. No unimplemented viewport/inspector rows or fake switches.

PluginSettings is an authoritative typed authoring service, registered by the project provider. shell::build_with_plugins and run_with_plugins accept explicit trusted OptionalProvider entries (a native Provider plus a default enabled value) and a preferences path. The default binary uses .axiom/plugin-settings.json relative to its working directory. No additional plugins are discovered by scanning files. The settings file contains version 1 and only optional role preferences; required roles cannot be toggled in the typed API or configured through JSON. Duplicate roles, incompatible selected revisions, missing selected dependencies and cycles are rejected. Disabling a required dependency is rejected rather than cascading silently. A successful toggle writes a bounded preferences snapshot via a same-directory temporary file and rename before publishing the new enabled state. Failure keeps prior desired state. The active state does not change until the host is relaunched; disabled providers are then omitted from Composition entirely, including their services and hooks. Removed optional roles are ignored when loading preferences. No dynamic library loading or live unloading. UI labels pending changes and errors. Tests cover replacement, required-role protection, optional dependency rejection, disk errors, and actual service presence/absence after rebuilding the host.

## Native settings window (v0.72.1)

Settings is a separate top-level winit window with its own surface, egui context, input and repaint scheduling. It has native resize, maximize and close behavior, independent of the editor. Closing Settings leaves the main window alive; closing the main window ends the application. The same authoritative PluginSettings service and UI appearance are shared. Navigation uses a fixed-width SidePanel; the CentralPanel and vertically scrolling plugin list expand to the available client area without a fixed maximum list height. Each row reserves room for its switch. No new dependencies. Published directly at the maintainer's explicit request without waiting for CI or claiming physical window verification.

## Scene View system plugin (v0.73)

The default central workspace now hosts the native Scene View role. Unity-inspired toolbar, perspective view, endless X/Z ground grid (below) and XYZ orientation indicator; right-drag or Alt+left-drag orbits, middle-drag pans, wheel zooms, Home resets. + Cube creates a real project node at ground level. Open saved projects to see authored objects and mesh/material assets. The required role appears enabled and locked in Plugins. The host can select a compatible SceneDriver via build_with_system_plugins. The default UI and scene share the existing window renderer overlay; Settings is still independent. No inspector or hierarchy yet. A scene initialization error falls back to a plain UI, and failed project extraction displays an error. Native Rust plugin errors are not generally sandboxed. Direct main publishing was requested; CI and physical tests are not claimed complete.

### Minimal viewport (v0.73.1)

The viewport shows the scene, Grid toggle, and XYZ orientation indicator only. The Scene title, cube creation button, Home button, object count, Perspective label and bottom navigation hints are removed. Camera controls and keyboard Home remain available. Existing project objects are unchanged. Object creation belongs to a later authoring tool.

## Hierarchy system plugin (v0.74)

A resizable left Hierarchy panel displays only real project nodes in parent-child order. Parents can expand/collapse, clicking a row selects the node, and clicking a mesh in Scene View selects the corresponding row (bounds-based picking). Selection is shared typed session state; it is not saved. A selected object has an orange bounds outline. No extra creation, rename, delete, reparent or inspector controls in this increment. An empty project has an empty tree. The hierarchy role is listed as required and locked in Settings. Compatible Rust replacements can be selected through build_with_authoring_plugins. Direct main publication requested; CI and physical window checks pending.

## Add Object (v0.75)

Both scene and hierarchy share the one-item context menu, Add Object (Russian label). The catalog opens in a separate native resizable window with drawn icons and Empty Object, 3D, 2D, Canvas categories on the left. Click an available object on the right to create and select it. Hierarchy row context creates a child; empty area and Scene View create a root. Right-button dragging keeps camera navigation. Empty Object has no mesh; Cube, Sphere, Cylinder, Capsule, Plane, Quad and Circle are real native mesh assets, with Quad/Circle usable as world-space 2D shapes. No screen-space UI or sprite renderer yet; Canvas is disabled. Save Project includes the created objects; no new dependencies. Direct main publication, CI not yet verified.

## Inspector and Project Explorer (v0.76)

Select a node in Hierarchy or Scene View to edit its name (Enter or focus loss), local Position XYZ, Rotation XYZ in degrees, and uniform Scale. Valid edits are committed to the authoritative project and saved by Save Project; invalid edits are rejected. The Mesh section identifies a mesh without editing materials. The right panel is resizable. The resizable bottom Project panel contains a folder tree and file/folder icons. Select a folder in the tree or double-click a folder tile; click a file to see its relative path and byte size in Inspector. F5 over the explorer refreshes its bounded listing. Only files within the configured resource root are shown; no import, deletion, rename or file execution. Both new roles are locked on in Settings. Direct main publication; checks pending.

## Builder and Runtime (v0.77)

File > Build Project (Russian menu) builds the current session, including unsaved committed Inspector edits, into a new builds/game-* folder in the trusted engine checkout. The editor remains responsive while Cargo runs locally. Status reports the verified executable path or an error. Builder is required and replaceable. Play in Scene View starts the current project in the viewport; click the viewport for WASD, R resets, Escape or Stop exits. Score/victory appear only during play. Grid and authoring selection overlays are hidden during play. Changing the authored scene or opening another project stops the preview; simulation never changes the authored snapshot. Rules v1/v2 are supported; no custom native-code linking, rule authoring UI or new game HUD.

## Native project dialogs (v0.77.1)

Open and Save invoke native platform dialogs through the desktop-only tinyfiledialogs binding. Save adds `.ascene` when needed and retains the existing no-overwrite contract; cancel does not change the session. The version-1 JSON content and validation are unchanged, and legacy `.axiom.json` snapshots still open. Linux requires an available graphical dialog helper (such as Zenity or KDialog); physical dialog behavior must be checked on the target OS. The standalone player also accepts older packages containing `project.axiom.json`.

## Editor repaint scheduling (v0.77.2)

Every native window forwards egui repaint requests to the winit event loop. Expired deadlines wake the loop explicitly; idle windows remain event-driven. Changes to shared project state schedule a follow-up frame so earlier panels reflect later edits in the same frame. Folder navigation requests a repaint. Native file dialogs run outside egui's frame/render callback. No scene format or persistence changes.

## Dockable workspace (v0.78)

Drag the Hierarchy, Inspector or Project tab to an indicated docking edge to split a group, or onto the tab bar to stack tools as tabs. Drop outside a dock target to create a movable floating panel inside the editor. Resize groups by dragging their separators. The initial arrangement remains Hierarchy left, Scene center, Inspector right and Project bottom. Required tools cannot be closed. The Scene tab remains on the main native GPU surface and may be grouped with other tabs; hiding it pauses the default viewport preview without accumulating time. Settings and Add Object remain independent native OS windows. The dock layout is session-local and resets on editor restart. Layout does not change scene files or ProjectSession. The host now supplies an egui::Ui to HierarchyView, InspectorView and ExplorerView rather than allowing them to create fixed side panels; their roles are revision 2. Custom implementations must render into the supplied region. The desktop-only egui_dock dependency is pinned to 0.16.0 for compatibility with egui 0.31. Physical docking interaction remains a maintainer acceptance step.

## Native tool windows (v0.78.1)

Dock separators have a smaller minimum extent and wider hit target. Drop near a highlighted edge for a split, or right-click a grouped tab and choose a split direction. Floating Hierarchy, Inspector and Project tools are promoted to independent resizable native OS windows. Drag an external tool by its native title bar to another monitor; drag its internal tab onto the main editor to dock at a leaf edge or center, or right-click the tab and choose Dock in editor. Closing a tool window docks it back rather than disabling the required role. Native tools share the original providers and ProjectSession; authoring mutations repaint all affected windows. Scene stays on the main GPU surface. Native positioning and cross-window drag require physical multi-monitor verification; Wayland may restrict window positioning. Layout remains session-local.

## Project asset browser (v0.79)

The Project tool has a resizable folder tree, back/forward/up navigation, clickable breadcrumbs, global case-insensitive search by resource path, file-type filters, list and scalable grid views, typed icons and lazy PNG/JPEG/PPM thumbnails. F5 or the refresh button rescans the bounded asset root. Only the root starts expanded. Double-click a folder to navigate, or an .ascene/legacy .axiom.json snapshot to open through the existing validated ProjectSession path. Single-click a file to select it in Inspector. Create Folder makes one new directory without overwriting; context actions reveal a containing directory in the OS file manager or copy a relative path. The default Explorer revision-2 contract is unchanged. The thumbnail worker handles one outstanding bounded decode, with a small texture cache that is invalidated on project refresh or egui texture-manager change when the tool is docked or detached. No external file execution, automatic asset import, rename or delete; file references and scene serialization are unchanged. Physical UI acceptance is pending.

## Camera system and object deletion (v0.80)

Add a Camera using the shared Add Object catalog. Camera nodes appear in Hierarchy, have the usual local Transform, and show a Camera component in Inspector with perspective field of view (10–120 degrees) and a Main Camera checkbox. The first camera becomes main automatically; choosing another transfers the main designation. Scene View draws selectable camera markers and a selected-camera frustum; Camera View shows the authored main camera without editor overlays, including projects without game rules. Play and the standalone desktop player use the saved main camera, falling back to the legacy project view if none is designated. Camera nodes are not renderable meshes. The current renderer uses world +Y up, local -Z forward, fixed near/far planes, and static authored camera poses; roll, orthographic projection and runtime following are not part of this milestone. Optional camera metadata is stored in .ascene without changing older snapshots that have no cameras.

Right-click an object in Scene View or Hierarchy to select that exact object and show Add Object / Delete. Empty space keeps Add Object only. Delete on a focused selected hierarchy row or scene viewport queues the same authoring transaction; it is not intercepted by text fields or game-preview input. A parent deletion removes its subtree, associated empty/camera metadata, and selects another main camera if available. The project is validated before publication; references required by existing rules or animation cause rejection. Resource files and the node ID high-water mark are preserved. No new dependencies. Physical UI acceptance is pending.

## Rule-free Play and Build (v0.80.1)

New or empty scenes, static mesh scenes and animation-only scenes can now use the same Play/Stop and generic Builder paths as authored games. Missing rules select a neutral native runtime at startup without modifying the saved snapshot. No automatic player, score, gravity body, collider or objective is added. Explicit non-mesh objects and camera nodes remain invisible in the game; legacy unmeshed proxy objects remain visible without synthetic physics. The main camera and existing asset validation are retained. The toolbar/title show Playing instead of a dummy score. Existing rules v1/v2 continue unchanged; explicit v3 native games still require their linked host. Stop discards the runtime and restores authored batches. Physical window and complete package interaction remain hardware acceptance tasks.

## Cascade deletion (v0.80.2)

Delete and both object context menus stage the same validated project transaction. A subtree deletion removes its body/collider specs, empty and camera metadata, and animation tracks; an empty clip is removed. Ordinary obstacles delete immediately. If a player, pickup, referenced script rule or explicitly linked native scene is affected, the main editor shows a confirmation dialog (also when the request originates in a detached Hierarchy). Cancel leaves the project unchanged. Confirmation is bound to the exact document revision; stale candidates are rejected. Entire affected script rules are removed rather than partially rewriting their actions. Remaining score targets and guards are not inferred or adjusted; the warning explains they may become unreachable. Losing the required player or last objective converts a v1/v2 project into portable physics-only rules v4, preserving unrelated bodies. Existing native v3 projects retain their linked-host requirement. Resource files, material settings and node ID high-water marks are retained. The next frame synchronizes all tools and stops an obsolete runtime preview. No undo history is introduced.

## Colliders (v0.81)

The required replaceable Colliders plugin provides Add Component > Box Collider / Sphere Collider in Inspector, or edits an existing body (including legacy sample bodies). Add fits the shape around the object's world-space origin and actual transformed mesh, defaults to static, and creates portable physics-only rules v4 when none exist. Inspector edits shape, box full XYZ size or sphere radius, dynamic/static body and collision layer/mask bits; Fit to Mesh explicitly recalculates bounds. The current body spec is one centered world-axis box or sphere per node (parents may have colliders; undriven children follow a moving parent, static child colliders are carried with it, dynamic ones simulate on their own), not an independent local offset/rotation, trigger, capsule, mesh collider or compound Rigidbody. Scaling a mesh does not automatically rescale its explicit world-space body; use Fit to Mesh. Camera objects and incompatible legacy pickup/parent bodies are rejected rather than corrupting the scene. The selected collider is drawn in green in the authoring view; All Colliders toggles other outlines. Camera View/Play hide editor overlays. Empty collider-only nodes remain invisible in the game host. Remove Collider requires confirmation and leaves the object, transform, mesh and resource files untouched. Removing a required player collider explicitly warns that v1/v2 objectives and scripts will be disabled, retaining other bodies in portable v4; explicit native v3 remains linked and clears its player binding. Confirmation is revision-bound. Play and Builder use the same validated existing body specifications. No new dependencies or physics solver changes.

## Scripts system (v0.82)

## Unified component menu (v0.82.1)

Inspector owns one centered Add Component menu after all rendered components and error messages. It is also visible but disabled when no scene object is selected or an asset file is selected. Colliders and Scripts contribute Physics and Scripts entries through their driver menu hooks. Box/Sphere Collider, New Script, Existing Script and legacy conversion are all inside this menu. Already attached or incompatible components are disabled, with reasons; (the single-collider and single-script restrictions of that time are gone.) The attachment dialog is bound to the selected document revision. Existing component controls (shape, size, source editing, removal) remain inside their respective sections. Camera creation remains in the existing object catalog. No scene format or runtime changes.

## Materials (v0.83)

Every mesh object has a Material section below Mesh and above the other components. New primitives use the standard metallic/roughness PBR defaults; existing imported mesh defaults are preserved. The material picker selects Mesh Default, a shared named material, or New Material (with a name dialog). Named materials are independent of geometry, are shared across assignments within a project, and persist in the scene snapshot. Select Standard PBR, Legacy Lit, Unlit, or a validated custom .wgsl fragment extension; choose base color, albedo, normal (strength/flip Y), metallic and roughness factors/maps and RGB emission. Texture maps use linear red channel times the scalar for metallic/roughness; albedo uses sRGB. Refresh Resources rescans the existing bounded project tree. Apply commits a validated shared material edit; Revert discards a draft. Existing assets are not overwritten. The Scene View and generic player use the same material definitions, per-mesh/material batches and per-batch shader pipelines. Builder packages referenced image and shader files. Current renderer is opaque only; no transparent, multi-slot submesh, separate material asset file, or custom vertex shader authoring in this increment. Existing 16 non-default mesh/material batch limit is enforced before publishing assignments. Physical GPU testing remains open. New Script asks for its filename before creating the .rhai file; duplicate or invalid names are rejected and Cancel creates nothing.

## Hierarchy drag-and-drop (v0.84)

Hierarchy rows are native egui drag sources and validated drop targets. Drop a node onto another object to make it a child; dropping it on the Scene root strip detaches it. A move preserves the moved node's world pose (and consequently every descendant's world pose), updates the authoritative parent relationship and reorders the serialized scene into parent-first depth-first order. The destination expands and the moved object remains selected. Invalid self/descendant drops, stale revision payloads, incompatible transforms and project component constraints are rejected atomically and shown in the Hierarchy. No duplicate scene or UI-only parenting state is introduced. Parent-relative per-axis scale is preserved; under a rotated, non-uniformly scaled parent the closest local transform is kept (as in Unity). Reordering siblings independently is not yet exposed.

## More than one component of a kind

Adding a component the object already has adds another one with its own Inspector section (one undo step). These repeat: scripts; Box, Sphere, Capsule and Mesh Colliders; joints and Constant Force; Audio Source; Particle System; Light; Halo, Lens Flare, Line and Trail Renderer, Projector, Visual Effect, Billboard, Sprite, Sprite Shape Renderer, Sprite Mask, Particle System Force Field, Wind Zone, Volume, Video Player, Playable Director, UI Document, Light Probe Group and Proxy Volume, Occlusion Area and Portal, Reflection Probe, Decal Projector; the six constraints; NavMesh Obstacle and Off Mesh Link; Shadow and Outline.

One per object, as in Unity (`DisallowMultipleComponent`) or because there is one of what they set: Transform, Rect Transform, Rigidbody, Articulation Body, Character Controller, Wheel Collider, Cloth, Terrain and Terrain Collider, Mesh Filter and Mesh Renderers, material, Camera, Animator, Animation, NavMesh Agent, Canvas and its scaler and group, layout groups and fitters, graphics and controls (Image, Text, Button, Toggle…), masks, event components, Player Input, Grid, Tilemap, LOD Group, Sorting Group, Skybox, Flare Layer, Light Anchor, Streaming Controller, Canvas Renderer, the Audio Listener, Reverb Zone and each audio filter.

A command or a script that addresses the object (`ctx.play_sound`, `ctx.play_particles`, `set_audio {id}`) means its first component, like `GetComponent`. When the first is removed, the next takes its place. With several objects selected the Inspector shows only their first components.

In scene files each further component sits on its own hidden node: an empty child at the object's place, listed in `extras` (`{"57": {"owner": 3, "component": "collider"}}`). Hierarchy, object lists and `ctx.find` leave these nodes out; copies, prefabs and deletion include them. `project_session.object` gives them as `components`, so agents can address one by its id with the usual commands.

## Logo and shortcuts

`Logo.png` at the repository root is the only source: `crates/axiom-editor/build.rs` makes every icon from it at build time (any size, PNG, WebP or JPEG content), so replacing the file and rebuilding changes them all.

| | Windows | Linux | macOS |
|---|---|---|---|
| Window | title bar and taskbar | window icon (X11); on Wayland the shortcut's icon | Dock (macOS windows have no icon) |
| Program file | icon inside `axiom-editor.exe` | none (ELF files have none) | in the created `.app` |
| **Помощь › Создать ярлык** | `AXIOM Engine.lnk` on the desktop and in the Start menu | entry of the applications menu (`~/.local/share/applications`) | `~/Applications/AXIOM Engine.app` |

The shortcut starts the current executable in the current folder, where the editor looks for `assets/` and `plugins/`; create it again after moving either. Games made with **Build** do not get the logo.

## Scene view background

**Сетка** draws an endless grid on the plane y = 0 up to the horizon: cells of 1 m that turn into 10 m, 100 m and larger ones with distance and height, thicker-looking main lines, and the red X and blue Z axes through the origin. It is drawn by the renderer (`GridDraw`), hidden behind objects and on surfaces lying at the same height, and appears only in the Scene view through the editor's camera, never in the game.

**Небо** shows the sky behind the scene: the main camera's Skybox or the default gradient, whatever that camera clears to. Switched off, the background is plain dark. The Game view and built games show the main camera's own background; without a main camera, the default sky.
