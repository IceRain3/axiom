# AXIOM object scripting (v0.82)

Rhai is an embedded programming language, not the legacy declarative Game Rules format. A script is a UTF-8 .rhai file in the project asset root. Select an object in Inspector and use Add Component > New Script or Existing Script. One file may be attached to many different objects; each gets its own state. One script per non-camera object; a scripted object may have children, which follow its pose. Files are compiled on Play/build, not each frame. Stop discards the runtime. In-game reset restores the authored state and reruns start at the next fixed tick.

```rust
fn start(ctx) {
    ctx.state.speed = 3.0;
    ctx
}

fn update(ctx) {
    ctx.x += ctx.input_x * ctx.state.speed * ctx.dt;
    ctx.z += ctx.input_z * ctx.state.speed * ctx.dt;
    ctx.yaw += 45.0 * ctx.dt;
    ctx
}
```

Required update(ctx), optional start(ctx), both return ctx. All executable code belongs in functions; top-level statements are not executed. Helpers, variables, arithmetic, loops and conditionals are supported within execution limits. Use float literals for numeric fields.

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
| ctx.state | Per-object scalar map, persistent during Play |
| ctx.globals | Shared scalar map, processed in ascending authored node ID order |
| ctx.globals.status | Optional status string shown in game/editor title |
| ctx.destroy | Set true to remove this object from the live world only |
| ctx.play_sound / ctx.stop_sound | Set true to play or stop this object's Audio Source |
| ctx.emit_particles | Integer 0..2000: emit that many particles from this object's Particle System now |
| ctx.play_particles / ctx.stop_particles | Set true to start (with its burst) or stop emitting; living particles finish their life |
| ctx.touching | IDs of objects whose colliders touch or overlap this one (triggers included) |
| ctx.entered / ctx.exited | IDs that started / stopped touching since the previous tick |
| fn on_enter(ctx, other) / fn on_exit(ctx, other) | Optional; called once per entered / exited object before update, return ctx |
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
