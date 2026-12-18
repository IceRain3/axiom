# AXIOM object scripting

Rhai is an embedded programming language, not the legacy declarative Game Rules format. A script is a UTF-8 .rhai file in the project asset root. Select an object in Inspector and use Add Component › **Новый скрипт…** (asks for a name) or pick an existing script on the **Скрипты** page. An object may hold any number of script components (up to 32), the same script several times too, like MonoBehaviours; each component has its own state and its own public field values. Not on cameras. A scripted object may have children, which follow its pose. Files are compiled on Play/build, not each frame. Stop discards the runtime. In-game reset restores the authored state and runs awake/start again at the next fixed tick.

```rust
// Public fields: set per object in the Inspector, read as ctx.fields.
fn fields() {
    #{
        speed: 3.0,
        spin: slider(45.0, 0.0, 360.0),
        target: object(),
    }
}

fn order() { -100 }   // optional: run before scripts of order 0

fn start(ctx) {
    ctx.state.hits = 0;
    ctx
}

fn update(ctx) {
    ctx.x += ctx.input_x * ctx.fields.speed * ctx.dt;
    ctx.z += ctx.input_z * ctx.fields.speed * ctx.dt;
    ctx.yaw += ctx.fields.spin * ctx.dt;
    ctx
}
```

Every function is optional and gets ctx (handlers also a value) and returns ctx. All executable code belongs in functions; top-level statements are not executed. Helpers, variables, arithmetic, loops and conditionals are supported within execution limits. Use float literals for numeric fields.

## Script components

In the Inspector each script is its own component: the checkbox turns it on or off, **Скрипт** swaps its file (field values the new script also declares are kept), the public fields follow, then the code. The ⋮ menu has **Сбросить поля**, **Выше** / **Ниже** (order among the object's scripts), opening the file and **Удалить компонент**. Agents use `project_session.script`, `add_script` and `edit_script_component`.

**Public fields** come from `fn fields()`, a map of names to defaults; the Inspector shows them in declaration order with readable names (`move_speed` → Move Speed):

| Default | Field |
| --- | --- |
| `5.0` / `3` | number / integer |
| `true` | checkbox |
| `"text"` | text |
| `vec3(x, y, z)` | vector (`[x, y, z]`) |
| `color(r, g, b)` / `color(r, g, b, a)` | colour (`[r, g, b, a]`) |
| `object()` | an object of the scene: its id, −1 for none |
| `asset("sound")` | a project file (sound, image, prefab, material, script, data, model or any): its path, "" for none |
| `choice("walk", ["walk", "run"])` | one of the options |
| `slider(0.5, 0.0, 1.0)` | a number between min and max |
| `data("EnemyStats")` | a data asset of that data script (below): read as a map of its values, `()` for none |

Values set on an object are checked against the field's type; a value that no longer fits (the script changed) falls back to the default. Scripts can change `ctx.fields` while playing; reset restores the authored values.

**Lifecycle**: one tick (60 per second) runs these phases, each for every enabled script in execution order (lower `fn order()` first, then by object id and component order) before the next phase starts — like Unity:

1. `awake(ctx)` — once, for every script (disabled ones too) when the game starts;
2. `on_enable(ctx)` / `on_disable(ctx)` — when a script is turned on (at the start too) or off;
3. `start(ctx)` — once, before the script's first update;
4. contacts from the last physics step: `on_enter` / `on_stay` / `on_exit(ctx, other)` for every contact, and `on_trigger_enter/stay/exit` (a trigger is involved) or `on_collision_enter/stay/exit` (solid bodies);
5. `fixed_update(ctx)`;
6. events: pointer and UI events, input actions, timeline signals (`fn name(ctx, value)`);
7. `update(ctx)`;
8. `late_update(ctx)` — after every update (follow cameras, final adjustments);

then physics. `ctx.destroy = true` removes the object at the end of the phase, after its scripts' `on_disable` and `on_destroy(ctx)`. A script turns itself off with `ctx.enabled = false` (its `on_disable` runs at the next tick).

## Data assets (ScriptableObject)

A data asset is a file (`.adata`) holding values for a data script's fields — shared settings, item and enemy stats, level tables — like Unity's ScriptableObject. The data script only declares fields:

```rust
// Scripts/Data/EnemyStats.rhai
fn fields() { #{ hp: 10, speed: 2.5, name: "Goblin" } }
```

Select the script in the Project window and press **Создать ассет данных** in the Inspector: `Data/EnemyStats.adata` is created and selected, and the Inspector edits its values (saved to the file at once; **Сбросить поля** in its ⋮ menu). Scripts declare `stats: data("EnemyStats")`, pick the asset in the field's list and read `ctx.fields.stats.hp`. Values missing from the file, or no longer fitting the field, are the script's defaults. Data assets live outside scenes, so they cannot point at scene objects. Agents use `project_session.create_data_asset`, `set_data_field` and `asset`.

## Scripts working together

| Call | Like Unity | Result |
| --- | --- | --- |
| `ctx.find("Player")` / `ctx.find_all("Coin")` | `GameObject.Find` | the first live object with that name (−1 for none) / all of them |
| `ctx.find_script("GameManager")` | `FindObjectOfType<GameManager>()` | the object holding that script (a singleton's home), −1 for none |
| `ctx.component(id, "Health")` | `GetComponent<Health>()` | that script's `#{fields, state, enabled, slot}` on the object, `()` without it — read-only, as of the start of the current phase |
| `ctx.send(id, "on_hit", value)` | `SendMessage` | calls `on_hit(ctx, value)` on the object's scripts in the events phase (the same tick when sent before it, else the next) |
| `ctx.broadcast("on_start_level", value)` | `BroadcastMessage` | the same for every script |
| `ctx.name` | `gameObject.name` | this object's name |

A **singleton** is a script on one object that others reach with `ctx.find_script`, reading its state with `ctx.component` and changing it through messages; `ctx.globals` is a map every script shares.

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
    ctx
}
```

| Field / function | Purpose |
| --- | --- |
| ctx.x/y/z | Current world position, writable |
| ctx.vx/vy/vz | Physics velocity, writable for dynamic body |
| ctx.yaw | Visual yaw offset in degrees, writable; does not rotate collider |
| ctx.dt / ctx.time | Fixed-step seconds / elapsed simulation time |
| ctx.input_x / ctx.input_z | Sampled movement input (the move_x / move_z actions; 0 when absent) |
| ctx.input.name | Value of a Project Settings input action: an axis −1…1, a button 0 or 1 |
| ctx.pressed.name / ctx.released.name | True on the one tick the action was pressed / released |
| ctx.id / ctx.has_body / ctx.dynamic | Object ID and body information |
| position_of(ctx.nodes, id) | Read-only position snapshot at tick start, empty array if absent |
| ctx.state | This script component's map, persistent during Play: up to 64 entries of numbers, true/false, text, function pointers, and arrays and maps of them (4 deep, 512 values in all) |
| ctx.fields | This component's public field values (see above), writable during Play |
| ctx.enabled / ctx.slot | Whether the component is on (set false to turn it off) / its place among the object's scripts |
| ctx.globals | Map shared by all scripts, passed along in execution order |
| ctx.globals.status | Optional status string shown in game/editor title |
| ctx.destroy | Set true to remove this object from the live world only |
| ctx.play_sound / ctx.stop_sound | Set true to play or stop this object's Audio Source |
| ctx.emit_particles | Integer 0..2000: emit that many particles from this object's Particle System now |
| ctx.play_particles / ctx.stop_particles | Set true to start (with its burst) or stop emitting; living particles finish their life |
| ctx.touching | IDs of objects whose colliders touch or overlap this one (triggers included) |
| ctx.entered / ctx.exited | IDs that started / stopped touching since the previous tick |
| fn on_enter / on_stay / on_exit(ctx, other) | Optional; called for each object that started / keeps / stopped touching (also `on_trigger_*` and `on_collision_*`), before fixed_update |
| fn on_pointer_click(ctx, event) and the other `on_<event>(ctx, event)` | Optional; called before update when the Event System sends that event to this object (see below), return ctx |
| ctx.hovered / ctx.selected | Object under the pointer / the selected object (-1 for none); needs an Event System |
| ctx.select | Set an object id to select it, -1 to select nothing |
| ctx.player / ctx.joined / ctx.device | On a Player Input object: player number (-1 elsewhere), whether it joined, its device (`keyboard`, `gamepad1`…); its ctx.input reads only that device |
| fn on_<action>(ctx, value) | With a Player Input (Send Messages): an action was pressed, released or changed, e.g. `fn on_jump(ctx, value)` |
| fn on_player_joined(ctx, player) / on_player_left | On the Player Input Manager's object; `player.index`, `player.id`, `player.device` |
| ctx.join_player | On any script: set a device number (0 keyboard, 1–4 gamepads) to join the next player with it |
| ctx.destination | On a NavMesh Agent's object: where the agent goes — `[x, y, z]` or `()`; set it to `[x, y, z]` or an object id to send the agent there (the object's position at that moment), `()` to stop (see [navigation.md](navigation.md)) |
| ctx.remaining_distance / ctx.has_path / ctx.on_link / ctx.on_navmesh / ctx.agent_speed | On a NavMesh Agent's object: path length left, whether it is walking a path, crossing an Off Mesh Link, standing on the floors, its speed |
| ctx.add_force / ctx.add_torque | Set `[x, y, z]` to push / turn this object's Rigidbody for this step (newtons, newton-metres) |
| ctx.move / ctx.simple_move | On a Character Controller's object: `ctx.move = [dx, dy, dz]` moves by that much this step; `ctx.simple_move = [x, 0, z]` walks at that speed (m/s) with gravity |
| ctx.is_grounded / ctx.controller_velocity | On a Character Controller's object: standing on walkable ground; its last velocity `[x, y, z]` |
| ctx.motor_torque / ctx.brake_torque / ctx.steer_angle | On a Wheel Collider's object (that wheel) or on the vehicle's object (its driven / steered wheels, all brakes); read back the current values |
| ctx.rpm / ctx.wheel_grounded | On a Wheel Collider's object: wheel speed and whether it touches the ground (see [physics-components.md](physics-components.md)) |
| ctx.play_video / ctx.pause_video / ctx.stop_video | On a Video Player's object: set true to play, pause or stop (rewind) it |
| ctx.video_time / ctx.video_length / ctx.video_playing | On a Video Player's object: seconds into the clip, the clip's length, whether it plays |
| ctx.play_timeline / ctx.pause_timeline / ctx.stop_timeline | On a Playable Director's object: set true to play, pause or stop (back to its start time) the timeline |
| ctx.timeline_time / ctx.timeline_length / ctx.timeline_playing | On a Playable Director's object: the timeline's time, length and state |
| fn on_signal(ctx, name) | On a Playable Director's object: a Signal track marker was passed |
| fn on_click(ctx, name) | On a UI Document's object: a Button or Toggle named `name` was clicked (a Toggle flips first) |
| ctx.ui_text / ctx.ui_show / ctx.ui_value | On a UI Document's object: maps of element names — set a text (`ctx.ui_text = #{score: "10"}`), show or hide (`ctx.ui_show = #{menu: false}`), a Progress Bar's value or a Toggle (`ctx.ui_value = #{health: 50, sound: true}`); changes last until reset (see [media.md](media.md)) |
| ctx.text | On an object with a UI Text: its text, writable (`ctx.text = "Счёт: " + score`); the change lasts until reset (see [ui-controls.md](ui-controls.md)) |
| ctx.value | On a UI control: a Toggle's `true`/`false`, a Slider's or Scrollbar's number, a Dropdown's option index or an Input Field's text; writable |
| fn name(ctx, value) | Named in a UI control's call list (Button **При нажатии**, **При смене**, Input Field **Конец ввода**): gets the Button's id, the Toggle's flag, the number, the option index or the text |
| ctx.screen / ctx.rect | With a Canvas in the scene: the game screen `[width, height]` in pixels, and this object's laid-out rectangle `[x, y, w, h]` — screen pixels from the top left on a screen-space canvas, canvas units from its lower left on a world-space one; absent for objects outside canvases (see [ui-layout.md](ui-layout.md)) |

Input actions are defined in **Файл → Настройки Player Input** (`ProjectSettings.json` in the asset root). The defaults are `move_x` (A/D, ←/→), `move_z` (W/S, ↑/↓), `jump` (Space) and `fire` (left mouse button). A missing action reads as an absent map entry, so use `ctx.pressed.jump ?? false` in scripts meant for any project.

Collisions and triggers are observed after each physics step and reported at the next tick. A collider marked **Триггер** reports overlaps but never pushes bodies apart; contacts between two static colliders are not reported, so give the moving object a Rigidbody (or a dynamic collider):

```rust
// On a trigger zone: open the gate when the player walks in.
fn on_enter(ctx, other) {
    ctx.globals.status = "Вошёл объект " + other;
    ctx.play_sound = true;
    ctx
}

fn update(ctx) { ctx }
```

Use the dynamic velocity fields for Rigidbody-like movement and let physics advance positions. Direct x/y/z writes teleport a body. Static bodies require zero velocity. Scripts cannot animate a parent hierarchy or camera in this release. Use current world-space collider sizes; visual yaw does not rotate the physical box. Script errors abort the tick and are surfaced by the host. A script may leave a partially advanced live tick on error; Stop restores the original authoring scene. Runtime session save/restore is rejected for scripted games until behavior state serialization is implemented.

See the [Rhai language book](https://rhai.rs/book/) for language syntax. Not all library features are enabled by AXIOM.

New Script now opens a filename dialog. Enter a name such as PlayerMovement (the .rhai extension is appended); existing files are not overwritten, and Cancel makes no changes.

## Pointer and navigation events

With an **Event System** and its **Standalone Input Module** in the scene (**Добавить объект → UI → Event System**), the mouse over the game view and the navigation actions become events of objects, like Unity's `IPointerClickHandler` and friends. A **Physics Raycaster** on a camera object finds colliders under the pointer; a **Graphic Raycaster** finds the visible objects (mesh boxes) of its object's hierarchy through the camera showing the game. The nearest hit wins. An event goes to the hit object or, when it has no handler, to the first parent that has one. Events: `pointer_enter`, `pointer_exit` (along the hierarchy, as in Unity), `pointer_down`, `pointer_up`, `pointer_click` (released over the object it was pressed on, not after a drag), `initialize_potential_drag`, `begin_drag` (after the Event System's drag threshold), `drag`, `end_drag`, `drop` (on the object under the pointer, `event.other` is the dragged one), `scroll`, `select`, `deselect` (pressing an object that handles `select` selects it; pressing empty space deselects), `update_selected` (every tick), `move` (the input module's axes, with repeat delay and rate), `submit` and `cancel`.

A script handles an event with `fn on_<event>(ctx, event)`; `event` has `kind`, `button` (0 left, 1 right, 2 middle), `x`, `y` (pixels in the view), `dx`, `dy`, `scroll`, `point` ([x, y, z] of the hit or `()`), `distance`, `other` (object id or -1) and `move_x`, `move_y` (-1, 0 or 1; up is +1). An **Event Trigger** component lists events of its object with an action each: call a script function `name(ctx, event)` on a target object, play or stop its sound or particles, play an Animator clip, destroy it or select it.

```rust
// A button: click to toggle a door, glow while hovered.
fn on_pointer_enter(ctx, event) { ctx.play_particles = true; ctx }
fn on_pointer_exit(ctx, event) { ctx.stop_particles = true; ctx }
fn on_pointer_click(ctx, event) { ctx.globals.door_open = !(ctx.globals.door_open ?? false); ctx }
fn update(ctx) { ctx }
```
