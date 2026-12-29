[[Русский|Скрипты]] · **English**

A script is a `.rhai` text file put on an object as a component. The language, [Rhai](https://rhai.rs/book/), looks like Rust and JavaScript but is simpler. A script cannot harm the computer: it has no access to files, the network or programs.

## The main rule

The engine calls the script's functions and gives them `ctx`: the object itself and everything around it. Change `ctx` and the game changes, at once:

```rust
fn update(ctx) {
    ctx.x += 1.0 * ctx.dt;
}
```

There is no need to return `ctx`. Old scripts that end with a `ctx` line work as before.

## The language in a minute

```rust
fn double(value) { value * 2 }

fn start(ctx) {
    let speed = 5.0;             // a number with a fraction
    let lives = 3;               // a whole number
    let name = "Player";
    let list = [1, 2, 3];
    let map = #{hp: 10, mana: 5};
    if lives > 0 && speed > 1.0 {
        name += " " + lives;
    } else {
        name = "Nobody";
    }
    for item in list { lives += item; }
    while lives > 5 { lives -= 1; }
    map.hp -= double(2);
    let safe = map.armor ?? 0;   // no such value: take 0
    print(`${name}: ${map.hp} and ${safe}`);
}
```

A whole number divided by a whole number is whole: `5 / 2` is `2`. For a fraction write `5.0 / 2.0`.

### A function inside a script

A short function is written on the spot: `|x| x * 2`. It sees the variables around it, and `ctx`:

```rust
let bonus = 5;
let doubled = [1, 2, 3].map(|x| x * 2 + bonus);       // [7, 9, 11]
let near = ctx.state.enemies.filter(|id| id.distance_to(ctx.id) < 10.0);

let hits = 0;
let hit = || { hits += 1; };
hit.call(); hit.call();                                // hits is 2 now
```

An ordinary function `fn damage(ctx, x)` sees only what it is given. Functions cannot be kept in `ctx.state`.

## What is called when

Every function is optional. One tick of the game is 1/60 of a second, and in it, in order:

| No. | Function | When |
| --- | --- | --- |
| 1 | `awake(ctx)` | once, when the object appears in the game |
| 2 | `on_enable(ctx)`, `on_disable(ctx)` | the script or the object was switched on or off |
| 3 | `start(ctx)` | once, before the first `update` |
| 4 | `on_enter`, `on_stay`, `on_exit(ctx, other)` | contacts |
| 5 | `fixed_update(ctx)` | every tick |
| 6 | `on_…(ctx, value)` | messages, mouse, buttons, input |
| 7 | timers | `ctx.after`, `ctx.every`, `ctx.run` |
| 8 | `update(ctx)` | every tick |
| 9 | `late_update(ctx)` | every tick, after all `update` calls |

Physics comes next. When an object goes away, `on_destroy(ctx)` is called.

### In every frame

There may be more frames than ticks: a 144 Hz monitor shows two or three between two ticks. The engine shows objects on their way from the last tick to the new one by itself, so movement is even, though the picture is up to one tick behind the simulation.

`frame_update(ctx)` is called once in every frame, after its ticks. It is for the camera and the mouse:

```rust
fn frame_update(ctx) {
    ctx.yaw -= ctx.mouse_dx * 0.15;
}
```

- `ctx.dt` is the time since the last frame here, and `ctx.mouse_dx`, `ctx.scroll`, `ctx.key_down` and `ctx.pressed` tell what happened since then. Read the mouse either in `frame_update` or in `update`: both see the same movement.
- Objects are where they are seen here. A camera that puts itself beside the player does not tremble.
- Leave walking, forces and the rules of the game in `update`: it runs exactly 60 times a second on every computer.

Jump to another place with `ctx.teleport(point)`: the object is there at once and does not travel the way. The engine knows long jumps by itself. `ctx.smooth = false` switches the smoothing off for an object.

### Very large worlds

Far from the centre numbers lose their precision and movement trembles. Large worlds therefore put everything back to the centre from time to time:

```rust
fn update(ctx) {
    if ctx.position.length > 2000.0 {
        ctx.shift_world(-ctx.position);
    }
}
```

`ctx.shift_world(vector)` moves everything at once: objects, bodies, cloth, the navigation mesh with its paths, particles and trails. Nothing collides by it, and the picture does not jump. Move points that a script keeps by the same vector yourself. Particles of a Visual Effect and top-level objects whose place an animation sets are not moved. Call it in `update`: in `frame_update` it is an error.

Each step runs for **all** scripts before the next one begins. So `start` can look for objects another `awake` prepared, and in `late_update` everything is already in place.

Here `fixed_update` and `update` run at the same rate, unlike Unity.

## Who goes first

```rust
fn order() { -100 }

fn update(ctx) { ctx.state.time = ctx.time; }
```

Lower goes first; without the function it is 0. With equal numbers the object's id decides, then the script's place in the Inspector.

## What a script remembers

```rust
fn start(ctx) {
    ctx.state.jumps = 0;      // this component only
    ctx.globals.level = 1;    // shared by every script
}

fn update(ctx) {
    let half = ctx.dt * 0.5;  // gone when the function ends
    if ctx.pressed.jump { ctx.state.jumps += 1; }
}
```

Both boxes hold numbers, text, `true`/`false`, `vec3`, colours, lists and maps. `ctx.globals` survives going to another scene. To keep data after the game is closed, there is `ctx.save`: [[Recipes]].

A look at one value is cheap at any depth, however much is beside it: `ctx.state.hp`, `ctx.state.slots[i].hp = 100`, `ctx.globals.teams[0].score += 1`. `push`, `pop`, `shift`, `remove`, `clear`, `truncate`, `len`, `is_empty` and `contains` work in place too:

```rust
fn start(ctx) { ctx.state.path = []; }

fn update(ctx) {
    ctx.state.path.push(ctx.x);
    if ctx.state.path.len() > 100 { ctx.state.path.shift(); }
}
```

What is taken whole is copied: `let s = ctx.state`, `let path = ctx.state.path`, `for slot in ctx.state.slots`, other functions of lists (`ctx.state.path.sort()`), and with `enemy.state.hp` the whole state. A copy lives on its own: write it back to keep what changed in it.

The fast way works when the parameter of the function is called `ctx`.

## Waiting

```rust
fn start(ctx) {
    ctx.after(2.0, "boom");          // once, in 2 seconds
    ctx.every(0.5, "tick", 10);      // every half a second, with a value
    ctx.run("blink");                // step by step, like a coroutine
}

fn boom(ctx) { print("boom"); }

fn tick(ctx, points) {
    ctx.state.score = (ctx.state.score ?? 0) + points;
    if ctx.state.score >= 50 { ctx.cancel("tick"); }
}

// Returns how many seconds to wait for the next step. Nothing returned: the end.
fn blink(ctx, step) {
    ctx.visible = !ctx.visible;
    if step < 5 { return 0.1; }
}
```

Timers follow game time: they stand still while the game is paused. When the object is switched off or destroyed, its timers are gone.

## Errors

A script with an error is switched off until the game restarts, and the rest of the game goes on. The **Console** shows the file and line; a double click opens the script. If the text of a script itself is wrong, the game does not start. The usual ones:

| Message | Cause |
| --- | --- |
| `Function not found: + ((), i64)` | adding to something that is not there yet: write `?? 0` |
| `there is no such object (its id is -1…` | `ctx.find` found nothing: check `if id != -1` |
| `object 12 is not in the game` | the object was destroyed: check `ctx.exists(id)` |
| `Expecting name of a property` | the language uses this word itself: `until`, `new`, `default`, `match`, `is`, `spawn` and others |
| `update took more than 10000000 operations…` | a loop that never ends or is too long; its line is in brackets. **File › Build Settings** sets the limit |

For yourself, write `print("text")`, `warn("careful")`, `error("bad")` or `debug(value)`. `ctx.draw_line` draws a line in the scene.

In one frame the Console takes up to 256 lines of `print` and up to 256 warnings and errors besides. When there are more, the older lines of the script that writes most are left out, and the Console says how many and whose they are.

Next: [[Objects from Scripts|Objects-from-Scripts]], [[Vectors and Math|Vectors-and-Math]], [[Recipes]].
