# AXIOM object scripting

A script is a UTF-8 `.rhai` file ([Rhai](https://rhai.rs/book/) 1.23) in the project's asset root, put on objects as a component with Add Component › **New Script…** or from the **Scripts** page. An object may hold up to 32 script components, the same script several times too, like MonoBehaviours; each has its own state and field values. Files are compiled on Play and at build time, never during a frame. Stop discards the runtime; an in-game reset restores the authored state and runs `awake` / `start` again.

The guide and the full reference are in the wiki, in [English](../wiki/en/Script-Basics.md) and [Russian](../wiki/ru/Скрипты.md): every property and function is in [ctx Reference](../wiki/en/ctx-Reference.md), whose lists and examples tests check against the engine. This page has what a host or tool author needs besides.

```rust
fn fields() {
    #{
        speed: 3.0,
        bullet: asset("prefab"),
        target: object(),
    }
}

fn update(ctx) {
    ctx.position += vec3(ctx.input_x, 0, ctx.input_z) * ctx.fields.speed * ctx.dt;
    if ctx.fields.target != -1 { ctx.look_at(ctx.fields.target); }
    if ctx.pressed.fire {
        let bullet = ctx.instantiate(ctx.fields.bullet, ctx.position + ctx.forward);
        if bullet != -1 { bullet.velocity = ctx.forward * 20.0; }
    }
}
```

## How it runs

- `ctx` is a handle, not a copy: reading or writing a property goes straight to the scene, and scripts called later see the change. Functions need not return `ctx`; scripts that still do work as before.
- Any other object is its id, an integer, with the same properties and functions: `enemy.position`, `enemy.destroy()`. `-1` is no object.
- `Behaviors::step` lends the scene (`Stage`) to the scripts for its duration by swapping it into the `Host` they share. Scripts reach nothing outside it: no files, network, processes or clock.
- Every write is checked (finite, in range, the right type, the object exists). A failed one is a script error with the file and line. The editor's Play and built games switch off the script the error started in until its object starts again, log it (`LogKind::Fault`) and go on (`Game::set_script_errors_stop(false)`); otherwise the step returns the error, as the check of a build wants it. `axiom project check <folder> [scene] [--seconds N]` plays scenes without a window and prints their errors as JSON.
- Positions are world space, up to 100 000 each way. An object's forward is its +Z axis, a camera's and a light's −Z. Angles are degrees, put together as in Unity and the Inspector (Z, then X, then Y).

**Order.** One tick (60 per second) runs these phases, each for all enabled scripts by `fn order()`, then object id, then component order: `awake`, `on_enable` / `on_disable`, `start`, contacts (`on_enter`, `on_trigger_*`, `on_collision_*`), `fixed_update`, handlers (events, input actions, signals, messages), timers, `update`, `late_update`; then navigation and physics. After the ticks of a frame `frame_update` runs once, with objects where they are seen (`smooth.rs`): between their places before and after the last tick, in proportion to the time since. A script that places an object there changes the tick's place only by what it changed, so turning a character in frames does not hold it back. `awake` of an instantiated object runs inside `instantiate`. `ctx.destroy` takes the object and its children at the end of the phase, after `on_disable` and `on_destroy`.

**The application** (`app.rs`). `ctx.fullscreen`, `window_size`, `vsync`, `fps_limit`, `shadow_quality`, `shadow_distance`, `texture_quality`, `antialiasing`, `reflections`, `master_volume` and the volumes of groups of sounds (`group_volume`, `set_group_volume`) are the player's `AppChoices`: the game holds them, a reset and another scene keep them, the host compares them with what it last did, does the rest and writes `<saves>.settings.json` beside the saved values. The file is untrusted: values no script could choose are dropped. `ctx.fps` counts the frames of the host; where ticks do not follow the clock (`set_wait_for_background`), `ctx.date` starts at a fixed moment, so that a check gives the same result every time.

**Time scale.** `ctx.time_scale` changes how long and how many ticks a frame has. At 0 the interface, events and scripts go on with `ctx.dt == 0`; physics, animation and timers stop.

## Prefabs and new objects

`Project::for_play(root)` reads which prefabs the scripts name (`asset("prefab")` fields, names in quotes such as `"Prefabs/Bullet"` and `fn prefabs() { #{ "Prefabs/Bullet": 300 } }`) and returns a `Playable { project, warnings }` holding switched-off instances of them: 64 of a small prefab, 32, 16 or 8 of larger ones, or as many as `fn prefabs()` says. Hosts run that project, as the editor, the build and the player do. Their nodes have ids from `POOL_IDS` (1 000 000 000) up and are never saved.

More are made while the game runs (`axiom_game::growth`). A `Supplier` (`axiom_project::supply`) pastes instances, a copy of an object or a whole scene into an empty project and starts that as a `Game` of its own with the code that starts every game, usually on a thread of `jobs`; the running game then takes its objects in between two ticks as instances that wait, ids from 2 000 000 000 up. Hosts hear of it by `Game::drain_growth` and may read what they need on the same thread (`Game::set_preparer`). A destroyed instance is reset and goes back. `Stage::id_of` puts the use of an instance above its node in the ids scripts get, so an old id is an error and never another object.

A changed component goes the same way: the supplier makes a game of the object with the change and what it is tied to, and `Stage::graft` moves the components of that kind over; what the object had at the start is kept for a reset.

An inactive object (`ctx.active = false`, or the checkbox in the Inspector) is parked: `World::park` sets its components aside, so no system visits it, and `unpark` brings them back.

## Requests to the host

`ctx.quit()`, `ctx.load_scene(name)` and the cursor go to the host: `HostRequest::{Quit, LoadScene}` and `Cursor`. The player loads the scene from the build, the editor from the project while playing, both on a thread (`SceneLoader` gives a `SceneReady`, whose rest is done by the thread of the window) while the scene before it goes on; a host that cannot load it calls `Game::scene_not_loaded`; `ctx.globals` is carried over. Scenes and prefabs a script names in quotes or fields are included in a build.

`ctx.save` / `ctx.load` keep up to 1024 values of 64 KB in one JSON file: `Project::saves_file` in the user's data folder for a built game, `saves/` next to `editor.json` in the editor.

## Script components in the Inspector

Each script is its own component: the checkbox turns it on or off, **Script** swaps its file (values the new script also declares are kept), the public fields follow, then the code. Agents use `project_session.script`, `add_script` and `edit_script_component`; `set_active` and `set_tag` change an object's switch and tag.

**Public fields** come from `fn fields()`, a map of names to defaults; the Inspector shows them in declaration order with readable names (`move_speed` → Move Speed):

| Default | Field |
| --- | --- |
| `5.0` / `3` | number / integer |
| `true` | checkbox |
| `"text"` | text |
| `vec3(x, y, z)` | vector (a `vec3`) |
| `color(r, g, b)` / `color(r, g, b, a)` | colour (`.r`, `.g`, `.b`, `.a`) |
| `object()` | an object of the scene: its id, −1 for none |
| `asset("sound")` | a project file (sound, image, prefab, material, script, data, model or any): its path, "" for none |
| `choice("walk", ["walk", "run"])` | one of the options |
| `slider(0.5, 0.0, 1.0)` | a number between min and max |
| `data("EnemyStats")` | a data asset of that data script (below): read as a map of its values, `()` for none |

Values set on an object are checked against the field's type; a value that no longer fits (the script changed) falls back to the default. Scripts can change `ctx.fields` while playing; reset restores the authored values.

## Data assets (ScriptableObject)

A data asset is a file (`.adata`) holding values for a data script's fields — shared settings, item and enemy stats, level tables — like Unity's ScriptableObject. The data script only declares fields:

```rust
// Scripts/Data/EnemyStats.rhai
fn fields() { #{ hp: 10, speed: 2.5, name: "Goblin" } }
```

Select the script in the Project window and press **Создать ассет данных** in the Inspector: `Data/EnemyStats.adata` is created and selected, and the Inspector edits its values (saved to the file at once; **Сбросить поля** in its ⋮ menu). Scripts declare `stats: data("EnemyStats")`, pick the asset in the field's list and read `ctx.fields.stats.hp`. Values missing from the file, or no longer fitting the field, are the script's defaults. Data assets live outside scenes, so they cannot point at scene objects. Agents use `project_session.create_data_asset`, `set_data_field` and `asset`.

## Scripts working together

`other.component("Health")` gives that script's live data (`.hp` is `state.hp`, else `fields.hp`), `other.invoke("hit", 5)` calls its function now, `other.send("on_hit", 5)` and `ctx.broadcast(…)` in the handlers phase. The older forms with the id as the first parameter (`ctx.component(id, "Health")`, `ctx.send(id, …)`) work too.

**Libraries** play the role of shared classes: a script lists them in `fn uses() { ["Lib/Unit", "Lib/Math"] }` (asset paths, `.rhai` optional) and gets their functions; its own functions replace library functions of the same name, and a library may use other libraries (each read once, at most 16, 4 levels deep). Rhai's object maps give objects with methods — a function called on a map sees it as `this`, and a map may hold function pointers:

```rust
// Lib/Unit.rhai: a "class"
fn unit_new(hp) { #{ hp: hp, hit: Fn("unit_hit") } }
fn unit_hit(damage) { this.hp -= damage; }

// Lib/Boss.rhai: a "subclass" — same shape, another hit
fn uses() { ["Lib/Unit"] }
fn boss_new(hp) { let boss = unit_new(hp * 2); boss.hit = Fn("boss_hit"); boss }
fn boss_hit(damage) { this.hp -= damage / 2; }

// Scripts/Arena.rhai
fn uses() { ["Lib/Boss"] }
fn start(ctx) {
    let boss = boss_new(10);
    boss.hit(4);              // boss_hit: hp 18
    ctx.state.boss = boss;
}
```

## Limits

8192 script components, 256 KB and 256 functions a file, 10 million operations a call (`script_operations` of the project), 4096 timers and messages, `ctx.state` up to 256 entries and 16 384 values, 8 levels of `invoke` and `instantiate` inside each other. `cargo test --release -p axiom-game script_speed -- --ignored --nocapture` measures the cost.

Runtime session save and restore is refused for games with scripts: their state is not serialized.

Input actions are defined in **File › Input Settings** (`ProjectSettings.json` in the asset root). A missing action reads as an absent entry: `ctx.pressed.dash ?? false`. Contacts are found after each physics step and reported at the next tick; two static colliders never report one.

## Pointer and navigation events

With an **Event System** and its **Standalone Input Module** in the scene (**Добавить объект → UI → Event System**), the mouse over the game view and the navigation actions become events of objects, like Unity's `IPointerClickHandler` and friends. A **Physics Raycaster** on a camera object finds colliders under the pointer; a **Graphic Raycaster** finds the visible objects (mesh boxes) of its object's hierarchy through the camera showing the game. The nearest hit wins. An event goes to the hit object or, when it has no handler, to the first parent that has one. Events: `pointer_enter`, `pointer_exit` (along the hierarchy, as in Unity), `pointer_down`, `pointer_up`, `pointer_click` (released over the object it was pressed on, not after a drag), `initialize_potential_drag`, `begin_drag` (after the Event System's drag threshold), `drag`, `end_drag`, `drop` (on the object under the pointer, `event.other` is the dragged one), `scroll`, `select`, `deselect` (pressing an object that handles `select` selects it; pressing empty space deselects), `update_selected` (every tick), `move` (the input module's axes, with repeat delay and rate), `submit` and `cancel`.

Elements of the interface are changed in place (`script_ui.rs`): `color`, `alpha`, `picture`, `fill`, `interactable`, `font`, `font_size`, `ui_position`, `ui_size`, `ui_scale`, `ui_rotation`, `ui_anchors`. The first change keeps what the scene had (`Stage::keep_ui`), so a restart restores it. Fonts and pictures named later are read off the frame. A move that no script on the selected object takes goes to the nearest control (`ui_edit.rs`); there is no selection until a script or the Event System makes one. Input Fields take `TextEdit`s from the host, which also owns the clipboard and tells which letter the pointer is at (`CanvasPainter::caret_at`).

A script handles an event with `fn on_<event>(ctx, event)`; `event` has `kind`, `button` (0 left, 1 right, 2 middle), `x`, `y` (pixels in the view), `dx`, `dy`, `scroll`, `point` (a `vec3` of the hit or `()`), `distance`, `other` (object id or -1) and `move_x`, `move_y` (-1, 0 or 1; up is +1). An **Event Trigger** component lists events of its object with an action each: call a script function `name(ctx, event)` on a target object, play or stop its sound or particles, play an Animator clip, destroy it or select it.

```rust
// A button: click to toggle a door, glow while hovered.
fn on_pointer_enter(ctx, event) { ctx.play_particles = true }
fn on_pointer_exit(ctx, event) { ctx.stop_particles = true }
fn on_pointer_click(ctx, event) { ctx.globals.door_open = !(ctx.globals.door_open ?? false) }
```
