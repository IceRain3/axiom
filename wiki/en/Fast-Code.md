[[Русский|Быстрый-код]] · **English**

Scripts in Rhai are handy, but each operation costs a lot: about 500 writes into a list in a millisecond. Walks over thousands of cells, noise for terrain and large meshes are written in a module: a small program in Rust that the game runs almost as fast as the engine itself. The rest of the game stays in Rhai.

| The work | Rhai | Module |
| --- | --- | --- |
| Fill 4096 numbers | 8.7 ms | 0.07 ms |
| Walk 4096 cells with 6 neighbours | is cut short | 0.04 ms |

## Making a module

Rust has to be installed, and once `rustup target add wasm32-unknown-unknown`.

```sh
axiom module new cells                       # a folder with an example
axiom module build cells MyGame/Modules      # makes MyGame/Modules/cells.wasm
```

The `axiom` command is built with the engine: `cargo build --release -p axiom-cli`.

In `cells/src/lib.rs` are ordinary functions:

```rust
use axiom_module_sdk::Bytes;

const N: i32 = 16;

#[no_mangle]
pub extern "C" fn open_sides(cells: Bytes) -> i32 {
    let cells = cells.to_vec();
    let full = |x: i32, y: i32, z: i32| {
        (x | y | z) & !(N - 1) == 0 && cells[((y * N + z) * N + x) as usize] != 0
    };
    let mut open = 0;
    for y in 0..N {
        for z in 0..N {
            for x in 0..N {
                if !full(x, y, z) {
                    continue;
                }
                for (a, b, c) in [(1, 0, 0), (-1, 0, 0), (0, 1, 0), (0, -1, 0), (0, 0, 1), (0, 0, -1)] {
                    open += i32::from(!full(x + a, y + b, z + c));
                }
            }
        }
    }
    open
}
```

## Calling it from a script

```rust
fn start(ctx) {
    let fast = ctx.get_module("Modules/cells.wasm");
    let cells = bytes(4096);
    cells.fill(1, 0, 2048);
    let open = fast.run("open_sides", [cells]);
    print(`open sides: ${open}`);
}
```

Write the whole path in the script: by it the module is loaded before the game starts and gets into the build.

| In the script | In the module's function |
| --- | --- |
| a whole number | `i32` or `i64` |
| a number with a fraction | `f32` or `f64` |
| `vec3` | three `f32` in a row |
| `floats`, `ints`, `bytes` | `Floats`, `Ints`, `Bytes` |
| a mesh of `ctx.create_mesh` | `Mesh` |

A list is copied into the module and back in one piece. Read it once (`to_vec()`), work, and write it once: `write(at, &values)`, or `set(&values)` for another length. The module replaces a mesh itself: `mesh.set(&data)`, where `data` is a `MeshData`. The answer `false` means that the memory of the game had no room for it and the mesh is as it was. `data.part("Materials/Water.amat")` begins a part with a material of its own: all that is added after it has that material.

A `static` in the module keeps its value between calls. `fail("why")` gives the script an error, `log("…")` writes a line to the console. `memory_used()` and `memory_limit()` tell how many bytes lists and meshes take and may take.

## In the background

Let long work run in the background, and frames will not notice it:

```rust
fn start(ctx) {
    ctx.state.heights = floats(65536);
    let fast = ctx.get_module("Modules/terrain.wasm");
    ctx.in_background(fast, "generate", [ctx.state.heights, 42], "on_ready");
}

fn on_ready(ctx, result) {
    print(`ready: ${ctx.state.heights[0]}`);
}
```

The module works on a copy of the lists. When it is done, between two ticks the new numbers are put into the script's lists and `on_ready` is called with what the function returned.

A list the module wrote into is replaced as a whole. What the script changed in it while the work ran is lost. So leave that list alone until `on_ready`, or give the background another one and take the numbers over yourself:

```rust
fn start(ctx) {
    ctx.state.map = floats(1000);
    ctx.state.fresh = floats(1000);
    let fast = ctx.get_module("Modules/terrain.wasm");
    ctx.in_background(fast, "generate", [ctx.state.fresh, 42], "on_ready");
}

fn on_ready(ctx, result) {
    // The script changed the map meanwhile: only the empty places are taken.
    for at in 0..ctx.state.map.len() {
        if ctx.state.map[at] == 0.0 { ctx.state.map[at] = ctx.state.fresh[at]; }
    }
}
```

Or ask yourself:

```rust
fn start(ctx) {
    ctx.state.job = ctx.get_module("Modules/terrain.wasm").start("generate", [floats(100), 42]);
}

fn update(ctx) {
    let job = ctx.state.job;
    if job.done && job.error == () { print(job.result); }
    if ctx.key_down("Escape") { job.cancel(); }
}
```

Every call in the background begins with a fresh module: it does not see a `static` of ordinary calls, and it does not reach objects of the scene. For a mesh, work the vertices out into lists and give them to `mesh.set` in `on_ready`.

## Limits and permissions

Beside `cells.wasm` there may be `cells.wasm.json`:

```json
{
  "memory_mb": 64,
  "call_ms": 250,
  "background_ms": 10000,
  "permissions": ["scene"]
}
```

| Field | What it means | Without the file |
| --- | --- | --- |
| `memory_mb` | how much memory it may take | 64 (up to 1024) |
| `call_ms` | how long the game waits for an ordinary call | 250 (up to 10,000) |
| `background_ms` | how long for one in the background | 10,000 (up to 600,000) |
| `permissions` | `"scene"`: change objects | none |

A module sees no files, network or clock. With the `scene` permission it reads and changes the same properties of objects as scripts: `Object::find("Door")`, `object.vector("position")`, `object.set("mass", 5.0)`. It can create and change them as well: `Object::create`, `Object::spawn("Prefabs/Shot", place)`, `object.copy(place)`, `object.destroy()`, `object.set_component("Light", r#"{"intensity": 5}"#)`, `object.component("Light")`, `object.enable_component("Light", false)`, `object.set_text("material", Some("Materials/Red.amat"))`, `Scene("Scenes/Cave").add(place)`. The scripts of new objects begin when the module is done.

Thousands of objects are placed at once: `positions(&objects)` and `set_positions(&objects, &places)`. A module casts rays itself: `Rays::new(50.0).ignore(me).cast(from, way)` gives an `Option<Hit>`, `cast_many(&rays)` the answers to many rays at once. Rays also have `layers(mask)` and `triggers(false)`.

A module that hangs or breaks down is stopped. The script gets an error, `fast.stopped` becomes `true`, and the game goes on. `fast.restart()` starts it anew with fresh memory.

When a Rust module panics, the error has the text of the panic and the line of the code: `pick panicked: index out of bounds: the len is 3 but the index is 5 (src/lib.rs:5)`. The module has to use `axiom-module-sdk` for it; build modules made before once more. When memory runs out, the error names the limit, `memory_mb`.

## Other languages

Any language that builds WebAssembly without WASI will do. The engine's functions are imports of `axiom_game`: `list_len`, `list_kind`, `list_read`, `list_write`, `list_resize`, `mesh_set`, `log`, `fail`, `panic`, `object_get`, `object_set`, `object_get_vector`, `object_set_vector`, `objects_get_positions`, `objects_set_positions`, `scene_raycast`, `object_set_mesh`, `object_find`, `object_set_text`, `object_create`, `object_spawn`, `object_copy`, `object_destroy`, `object_component`, `object_component_enable`, `object_component_read`, `scene_add`, `scene_progress`, `scene_unload`. Their parameters are in `crates/axiom-module-sdk/src/lib.rs`.
