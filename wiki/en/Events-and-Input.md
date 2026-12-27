[[Русский|События-и-ввод]] · **English**

## Keys and gamepad

A script asks not for a key but for an **action**. Which keys are bound to it is decided in **File › Input Settings**.

| Action | Bound at first |
| --- | --- |
| `move_x` | A and D, arrows, the left stick |
| `move_z` | W and S, arrows, the left stick |
| `jump` | Space, the gamepad's bottom button |
| `fire` | the left mouse button, the right bumper |

```rust
fn update(ctx) {
    if ctx.pressed.fire { print("pressed"); }        // one tick
    if ctx.input.fire > 0.5 { ctx.state.hold = 1; }  // held
    if ctx.released.fire { print("released"); }      // one tick
    if ctx.pressed.dash ?? false { print("dash"); }  // the action may not exist
}
```

`ctx.input_x` and `ctx.input_z` are short for `move_x` and `move_z`. Along Z, «forward» is −1.

To let the player choose the keys: [[Key Bindings|Key-Bindings]].

### A key directly

For trying things out and for keys the player will not change:

```rust
fn update(ctx) {
    if ctx.key_down("E") { print("open"); }          // one tick
    if ctx.key("Shift") { ctx.state.run = true; }    // held
    if ctx.key_up("Space") { print("released"); }
}
```

Names: letters and digits, `Space`, `Enter`, `Tab`, `Escape`, `Shift`, `Ctrl`, `Alt`, `Up`, `Down`, `Left`, `Right`, `F1`… The whole list is in [[Key Bindings|Key-Bindings]]. If scripts ask for `Escape`, this key no longer closes the game. A built game takes no other keys for itself.

### The mouse directly

```rust
fn update(ctx) {
    if ctx.mouse_down(0) {                   // 0 left, 1 right, 2 middle
        let hit = ctx.mouse_hit();           // what is under the cursor: a ray from the camera
        if hit != () { print(`${hit.id.name} at ${hit.point}`); }
    }
    ctx.yaw -= ctx.mouse_dx * 0.2;           // how far the mouse moved
    let zoom = ctx.scroll;                   // the wheel
    ctx.state.zoom = (ctx.state.zoom ?? 0.0) + zoom;
}

fn start(ctx) {
    ctx.cursor_locked = true;                // for first-person games: holds the cursor in its place
    ctx.cursor_visible = false;              // and hides it
}
```

`ctx.mouse_button(0)`: held, `ctx.mouse_up(0)`: released. `ctx.mouse` is the place in pixels from the top left corner. In the editor **Esc** lets a locked cursor go.

## Contacts

Both objects need colliders, and at least one a Rigidbody. Who notices whom:

| | Trigger | Plain collider | Rigidbody with “Kinematic”, Character Controller |
| --- | --- | --- | --- |
| Plain Rigidbody | `on_trigger_*` | `on_collision_*` | `on_collision_*` |
| Rigidbody with “Kinematic”, Character Controller | `on_trigger_*` | nothing | nothing |
| Collider without a Rigidbody | nothing | nothing | nothing |

As in Unity, two kinematic bodies, or a kinematic body and a wall, pass through each other silently: a script moves them, not physics. To hear of the meeting make one of the colliders a trigger. A trigger zone inside a character or a kinematic body does not report the body itself.

```rust
fn on_enter(ctx, other) { print("touched " + other); }
fn on_stay(ctx, other) { }
fn on_exit(ctx, other) { }
```

`other` is the other object's id, ready to be used: `other.name`, `other.destroy()`. Where and how hard they hit is in `ctx.contact`: [[Physics in Scripts|Physics-in-Scripts]]. `on_trigger_enter`, `on_trigger_stay`, `on_trigger_exit` are called only when one of the two is a trigger, `on_collision_enter`, `on_collision_stay`, `on_collision_exit` only for a real collision.

## The mouse on objects

Three things are needed: an **UI › Event System** object in the scene, a **Physics Raycaster** component on the camera and a collider on the object. The interface on the screen always comes before objects of the scene behind it, and a collider the camera is inside of (a first person player) does not get in the way of the mouse.

```rust
fn on_pointer_enter(ctx, event) { ctx.state.hot = true; }
fn on_pointer_exit(ctx, event) { ctx.state.hot = false; }
fn on_pointer_click(ctx, event) {
    print(`button ${event.button} at ${event.x}, ${event.y}`);
}
fn on_drag(ctx, event) {
    if event.point != () {
        ctx.x = event.point.x;
        ctx.z = event.point.z;
    }
}
```

| Function | When |
| --- | --- |
| `on_pointer_enter`, `on_pointer_exit` | the cursor came, went |
| `on_pointer_down`, `on_pointer_up` | a button was pressed, released |
| `on_pointer_click` | pressed and released on this object |
| `on_begin_drag`, `on_drag`, `on_end_drag` | dragging |
| `on_drop` | another object, `event.other`, was dropped on this one |
| `on_scroll` | the wheel, `event.scroll` |
| `on_select`, `on_deselect` | the object was selected, deselected |
| `on_submit`, `on_cancel`, `on_move` | submit, cancel, arrows on the selected one |

`event` holds `kind`, `button` (0 left, 1 right, 2 middle), `x`, `y`, `dx`, `dy`, `scroll`, `point` (the point on the object or `()`), `distance`, `other`, `move_x`, `move_y`.

The **Events › Event Trigger** component does the same without code.

## Several players

The **Input › Player Input** component makes an object a player with a device of its own, up to four in a scene. Its `ctx.input` reads only that device, and actions arrive as functions:

```rust
fn on_jump(ctx, value) {
    if value > 0.5 { ctx.vy = 5.0; }
}

fn update(ctx) {
    if ctx.joined { ctx.vx = ctx.input_x * 5.0; }
}
```

On the object with the **Player Input Manager**, `on_player_joined(ctx, player)` and `on_player_left(ctx, player)` are called, with `player.index`, `player.id` and `player.device`.
