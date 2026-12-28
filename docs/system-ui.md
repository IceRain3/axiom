# The editor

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
| **Файл** | **Новый проект…** (Ctrl+Shift+N), **Открыть проект…** (Ctrl+O), **Сохранить** (Ctrl+S, the open scene), **Сохранить проект как…** (Ctrl+Shift+S) — then **Настройки** (Ctrl+,: theme, zoom, plugins), **Настройки ввода** (the `player_input` window: input actions), **Настройки сборки** (the `build_settings` window: product name, player window, Build / Build and Run) — both open in their own window like Настройки and are not listed in **Окно** |
| **Правка** | **Отменить** (Ctrl+Z), **Повторить** (Ctrl+Y), plugin entries (Duplicate, Copy, Cut, Paste, Select All, prefabs…), **Играть / Пауза / Шаг** (Ctrl+P, Ctrl+Shift+P, Ctrl+Alt+P) |
| **Окно** | Scene (Ctrl+1), Game (Ctrl+2), Inspector (Ctrl+3), Hierarchy (Ctrl+4), Project (Ctrl+5), Console (Ctrl+Shift+C), then every plugin tab by name and plugin «Окно» entries; new plugin tabs appear here automatically (window panels such as Player Input do not) |
| **Помощь** | AXIOM version and the GitHub link |

Plugins may add items to **Файл**, **Правка** and **Окно**, or menus of their own, with `MenuEntry::new(menu, label, action).shortcut(…)`.

A **project** is a folder whose `assets/` subfolder is the resource root (a folder without `assets/` is its own root). New, Open and Save Project As use the system's dialogs (Explorer on Windows, panels on macOS, the desktop portal or zenity on Linux), owned by the editor window so they open on top of it; a never-saved scene is named in a save dialog too (inside the project):

- **Новый проект** asks for a location and a name in a save dialog and creates that folder (it must be new or empty), makes `assets/` with Scenes, Models, Materials, Scripts, Audio and Prefabs, default Project Settings named after the folder and `Scenes/Main.ascene` with a Main Camera and a Directional Light, and opens it.
- **Открыть проект** opens the folder's last scene, else `Scenes/Main.ascene`, else its first `.ascene`, else an empty unsaved scene. With unsaved changes it first asks «Сохранить изменения?»: **Да** saves (naming a never-saved scene) and goes on, **Нет** goes on without saving, **Отмена** stays. **Новый проект** asks the same.
- **Сохранить проект как** asks for a location and a name the same way, copies the resources to that new folder, saves the open scene there (at the same path, or `Scenes/Main.ascene` if it was never saved) and continues in the copy.
- The editor remembers the last 10 projects and the scene open in each (`editor.json` in `%APPDATA%\axiom` or `~/.config/axiom`, or `AXIOM_EDITOR_CONFIG`) and starts in the last one that still exists; without any, in `./assets`, else in a new project it makes in `./game`. The window title shows the project and the scene.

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
- The **Console** tab collects `print()` and `debug()` from Rhai scripts (with script path and line), script errors (the script is switched off and the game goes on) and editor messages; the status bar shows the newest line. The console keeps the last 1000 lines and is cleared when Play starts unless **Очищать при запуске** is off. The tab is drawn by the `console_view` WASM plugin (`console_basic`): level filters with counts, search, **Свернуть** (collapse identical lines), details of the selected line, and a double click opens the script.
- Agents use `project_session.save`, `console`, `clear_console`, `console_settings` and `log`; through `--control-stdio` also `play`, `stop` and `new_project` (see [protocol.md](protocol.md)).
- Plugins add menu items with shortcuts (the **Правка** entries come from `edit_tools`) and extension tabs listed in **Окно** (**Освещение** comes from `lighting_basic` and opens beside the Inspector; window panels such as **Настройки ввода** from `player_input` open from **Файл** in their own window). Lights are objects (Directional, Point, Spot Light) with a Light component edited by `light_basic`; sounds are Audio Source components edited by `audio_basic` and play in Play mode. Removing a plugin removes its entries and tab.

## More than one component of a kind

Adding a component the object already has adds another one with its own Inspector section (one undo step). These repeat: scripts; Box, Sphere, Capsule and Mesh Colliders; joints and Constant Force; Audio Source; Particle System; Light; Halo, Lens Flare, Line and Trail Renderer, Projector, Visual Effect, Billboard, Sprite, Sprite Shape Renderer, Sprite Mask, Particle System Force Field, Wind Zone, Volume, Video Player, Playable Director, UI Document, Light Probe Group and Proxy Volume, Occlusion Area and Portal, Reflection Probe, Decal Projector; the six constraints; NavMesh Obstacle and Off Mesh Link; Shadow and Outline.

One per object, as in Unity (`DisallowMultipleComponent`) or because there is one of what they set: Transform, Rect Transform, Rigidbody, Articulation Body, Character Controller, Wheel Collider, Cloth, Terrain (on a hidden node when the object has a mesh of its own) and Terrain Collider, Mesh Filter and Mesh Renderers, material, Camera, Animator, Animation, NavMesh Agent, Canvas and its scaler and group, layout groups and fitters, graphics and controls (Image, Text, Button, Toggle…), masks, event components, Player Input, Grid, Tilemap, LOD Group, Sorting Group, Skybox, Flare Layer, Light Anchor, Streaming Controller, Canvas Renderer, the Audio Listener, Reverb Zone and each audio filter.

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
