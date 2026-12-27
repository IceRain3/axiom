[[Русский|Назначение-клавиш]] · **English**

# Keys chosen by the player

**File › Input Settings** has the actions and their keys. A script can show these keys and let the player choose others. The engine keeps the choice itself, like the volume: it holds in all scenes and after a restart. Other scripts need no change, `ctx.pressed.jump` comes from the new key.

## A controls screen

The script goes on a window with the rows inside it:

```rust
// A row is a button called by its action and side: "jump plus", "move_x minus".
// Its child object "Key" with a Text component shows the key.
fn show(ctx) {
    for row in ctx.children {
        let parts = row.name.split(" ");
        if parts.len() < 2 || ctx.bindings(parts[0]) == () { continue; }
        let titles = "";
        for key in ctx.bindings(parts[0])[parts[1]] {
            if titles != "" { titles += ", "; }
            titles += ctx.key_title(key, "en");
        }
        let label = row.child("Key");
        if label != -1 { label.text = if titles == "" { "—" } else { titles }; }
    }
}

fn on_enable(ctx) { show(ctx); }

// On Click of the button of each row
fn on_change(ctx, button) {
    ctx.state.row = button.name;
    let label = button.child("Key");
    if label != -1 { label.text = "Press a key…"; }
    ctx.listen_key(10);                    // Escape or 10 seconds give up
}

fn without(keys, key) {
    let rest = [];
    for own in keys { if own != key { rest.push(own); } }
    rest
}

fn on_key_heard(ctx, key) {
    if key != () {
        // One key, one action: take it from all.
        for action in ctx.key_actions(key) {
            let now = ctx.bindings(action);
            ctx.set_bindings(action, #{
                minus: without(now.minus, key),
                plus: without(now.plus, key),
            });
        }
        // The keyboard and the gamepad change apart.
        let parts = ctx.state.row.split(" ");
        let pad = key.starts_with("Pad");
        let keys = [key];
        for own in ctx.bindings(parts[0])[parts[1]] {
            if own.starts_with("Pad") != pad { keys.push(own); }
        }
        let change = #{};
        change[parts[1]] = keys;
        ctx.set_bindings(parts[0], change);
    }
    show(ctx);
}

// The button Defaults
fn on_reset(ctx, button) {
    ctx.reset_bindings();
    show(ctx);
}
```

An axis has two sides, so `move_x` has two rows: `move_x minus` (left) and `move_x plus` (right).

## What a script can do

| | What it does |
|---|---|
| `ctx.actions` | the names of all actions of the project |
| `ctx.bindings("move_x")` | the keys of an action: `#{ minus: ["A", "Left"], plus: ["D", "Right"] }`; `()` when there is no such action |
| `ctx.set_bindings("jump", ["K"])` | other keys, up to eight |
| `ctx.set_bindings("move_x", #{ minus: ["J"] })` | one side of an axis; the other stays |
| `ctx.set_bindings("fire", [])` | an action without keys |
| `ctx.key_actions("K")` | the actions that are on this key: `["jump"]` or `[]` |
| `ctx.reset_bindings("jump")`, `ctx.reset_bindings()` | the keys of the project for one action or for all |
| `ctx.key_title("Space", "ru")` | the name for the screen, in Russian; `"en"` or no language: in English |
| `ctx.listen_key()`, `ctx.listen_key(5)` | wait for the next key, 10 seconds or as many as told |
| `ctx.stop_listening()`, `ctx.listening` | wait no more; whether it waits |

A key may do several actions, the engine does not forbid it. Decide yourself: take it away, as above, or ask the player.

### Waiting for a key

The answer comes to `on_key_heard(ctx, key)` on the object whose script called `listen_key`. `key` is the name of a key, a mouse button, a turn of the wheel or a gamepad button.

- While the game waits, presses do not reach it: neither the actions, nor `ctx.key`, nor the buttons of a menu. The key that was heard is silent too until it is let go.
- Escape, the time running out and leaving the window give `key == ()`. Escape itself cannot be given to actions.
- Waiting works while the game is paused.
- Sticks are not taken for keys. To hear them too, call `ctx.listen_key(#{ sticks: true })`. A stick is bound as a whole: in `plus` as it is, in `minus` the other way round.

### Menus do not break

A menu goes by the keys of the project settings, whatever the player chose, and always by the arrows and Enter. So the controls screen can be reached and put right without a mouse.

## Names of keys

| | Names |
|---|---|
| Letters, digits, signs | `A`…`Z`, `0`…`9`, `` ` ``, `-`, `=`, `[`, `]`, `\\`, `;`, `'`, `,`, `.`, `/` |
| Big ones | `Space`, `Enter`, `Tab`, `Backspace`, `CapsLock`, `Up`, `Down`, `Left`, `Right`, `F1`…`F12` |
| Left and right | `Shift`, `Ctrl`, `Alt`; `RightShift`, `RightCtrl`, `RightAlt` |
| Numpad | `Numpad0`…`Numpad9`, `NumpadAdd`, `NumpadSubtract`, `NumpadMultiply`, `NumpadDivide`, `NumpadDecimal`, `NumpadEnter` |
| Mouse | `MouseLeft`, `MouseRight`, `MouseMiddle`, `Mouse4`, `Mouse5`, `WheelUp`, `WheelDown` |
| Gamepad | `PadSouth`, `PadEast`, `PadWest`, `PadNorth`, `PadLB`, `PadRB`, `PadLT`, `PadRT`, `PadSelect`, `PadStart`, `PadLStick`, `PadRStick`, `PadUp`, `PadDown`, `PadLeft`, `PadRight`; the sticks `PadLeftX`, `PadLeftY`, `PadRightX`, `PadRightY` |

Signs and letters are places on the keyboard by the English layout: `W` stays where it is in others. The wheel presses an action for a moment, so read it with `ctx.pressed` and not with `ctx.input`.

`ctx.key("Shift")` asks about either Shift, the binding `Shift` only about the left one.
