[[Русский|Примеры-объектов]] · **English**

Four different games with the same means: [[objects from scripts|Objects-from-Scripts]], their components and scenes that are loaded on the way. The engine has nothing special for any of them. Each script goes on an empty object.

## Waves of enemies

The field `enemy` is the prefab of an enemy. A new wave comes when nobody of the last is left. How many enemies there may be is written nowhere.

```rust
// Waves.rhai
// Waves of enemies around the object, each larger than the last.
fn fields() { #{ enemy: asset("prefab"), first: 5, more: 3, pause: 2.0, radius: 12.0 } }

fn start(ctx) {
    ctx.state.wave = 0;
    ctx.state.alive = [];
    // Only a hint: the first instances are prepared in the background.
    ctx.prepare_prefab(ctx.fields.enemy, 40);
    ctx.after(ctx.fields.pause, "next_wave");
}

fn next_wave(ctx) {
    ctx.state.wave += 1;
    let count = ctx.fields.first + (ctx.state.wave - 1) * ctx.fields.more;
    for i in 0..count {
        let turn = 6.2832 * i / count;
        let at = ctx.position + vec3(sin(turn), 0, cos(turn)) * ctx.fields.radius;
        let enemy = ctx.instantiate(ctx.fields.enemy, at);
        if enemy == -1 { continue; }
        // The first enemy of every third wave is special.
        if ctx.state.wave % 3 == 0 && i == 0 {
            enemy.scale = 2.0;
            enemy.name = "Boss";
            enemy.add_component("Light", #{ color: color(1, 0.2, 0.1), intensity: 10.0, range: 6.0 });
        }
        ctx.state.alive.push(enemy);
    }
}

fn update(ctx) {
    if ctx.state.wave == 0 || ctx.state.alive.len() == 0 { return; }
    let left = [];
    for enemy in ctx.state.alive { if ctx.exists(enemy) { left.push(enemy); } }
    ctx.state.alive = left;
    if left.len() == 0 { ctx.after(ctx.fields.pause, "next_wave"); }
}
```

## Things built of parts

Anyone sends the plan, a button for example: `bench.send("on_build", [#{ part: "frame", at: vec3(0, 0, 0) }, #{ part: "wheel", at: vec3(1, 0, 1) }])`.

```rust
// Assembly.rhai
// A thing of parts: the plan is a list of #{ part, at }.
fn parts() {
    #{
        frame: #{ model: "Cube", size: vec3(2, 0.4, 3), mass: 4.0 },
        wheel: #{ model: "Cylinder", size: vec3(0.8, 0.3, 0.8), mass: 1.0 },
        lamp: #{ model: "Sphere", size: vec3(0.3, 0.3, 0.3), mass: 0.2, light: 5.0 },
    }
}

fn start(ctx) { ctx.state.made = -1; }

// Build it after the plan; the last thing goes.
fn on_build(ctx, plan) {
    if type_of(plan) != "array" { return; }
    if ctx.state.made != -1 && ctx.exists(ctx.state.made) { ctx.state.made.destroy(); }
    let whole = ctx.create_object("Assembly", ctx.position);
    let size = vec3(0, 0, 0);
    let mass = 0.0;
    for step in plan {
        let kind = parts()[step.part];
        if kind == () { warn("no part " + step.part); continue; }
        let part = ctx.create_object(step.part, ctx.position + step.at, whole);
        part.model = kind.model;
        part.scale = kind.size;
        if "light" in kind { part.add_component("Light", #{ intensity: kind.light, range: 5.0 }); }
        mass += kind.mass;
        let reach = vec3(step.at.x.abs(), step.at.y.abs(), step.at.z.abs()) + kind.size * 0.5;
        size = vec3(max(size.x, reach.x), max(size.y, reach.y), max(size.z, reach.z));
    }
    // One box for the whole thing, its mass is that of the parts.
    whole.add_component("Box Collider", #{ size: size * 2.0 });
    whole.add_component("Rigidbody", #{ mass: max(mass, 0.1), rotate: true });
    ctx.state.made = whole;
}

// Another one like it, with all parts and what was changed on them.
fn on_copy(ctx, at) {
    if ctx.state.made != -1 { ctx.instantiate(ctx.state.made, at); }
}

// A light that is off remembers its settings.
fn on_light(ctx, on) {
    if ctx.state.made == -1 { return; }
    for part in ctx.state.made.children {
        if part.has_component("Light") { part.enable_component("Light", on); }
    }
}
```

## An open world of scenes

The world is cut into cells: `Scenes/World_0_0`, `Scenes/World_1_0` and so on. Near the player they are there, far away they are not. A cell without a file is just not there, and the console says so.

```rust
// World.rhai
// Scenes as cells around the player.
fn fields() { #{ player: object(), cell: 20.0, near: 1, folder: "Scenes/World_" } }

fn start(ctx) { ctx.state.cells = #{}; }

fn update(ctx) {
    if ctx.fields.player == -1 { return; }
    let cell = ctx.fields.cell;
    let x = floor(ctx.fields.player.x / cell + 0.5).to_int();
    let z = floor(ctx.fields.player.z / cell + 0.5).to_int();
    let near = ctx.fields.near;
    // New ones load in the background: the game does not wait.
    for dz in -near..=near {
        for dx in -near..=near {
            let key = `${x + dx}_${z + dz}`;
            if key in ctx.state.cells { continue; }
            let at = vec3((x + dx) * cell, 0, (z + dz) * cell);
            ctx.state.cells[key] = #{ x: x + dx, z: z + dz, scene: ctx.add_scene(ctx.fields.folder + key, at) };
        }
    }
    // Far ones are unloaded and give their memory back.
    for key in ctx.state.cells.keys() {
        let one = ctx.state.cells[key];
        if (one.x - x).abs() > near + 1 || (one.z - z).abs() > near + 1 {
            one.scene.unload();
            ctx.state.cells.remove(key);
        }
    }
}

// The names are put together of pieces, so a build needs them in full.
fn scenes() {
    ["Scenes/World_-1_0", "Scenes/World_0_0", "Scenes/World_1_0", "Scenes/World_2_0"]
}
```

## A level editor inside the game

Buttons and the mouse are the ordinary interface of a game, which sends messages: `editor.send("on_place", #{ model: "Cube", at: hit.point })`, `editor.send("on_save", 0)`.

```rust
// Editor.rhai
// The player places things, changes them and saves the level.
fn fields() { #{ snap: 1.0 } }

fn start(ctx) {
    ctx.state.things = [];
    on_load(ctx, 0);
}

fn put(ctx, thing) {
    let id = ctx.create_object(thing.model, vec3(thing.at[0], thing.at[1], thing.at[2]));
    id.model = thing.model;
    id.yaw = thing.yaw;
    id.tag = "placed";
    for name in thing.parts.keys() { id.add_component(name, thing.parts[name]); }
    ctx.state.things.push(id);
    id
}

// Place a thing on the grid.
fn on_place(ctx, what) {
    if type_of(what) != "map" { return; }
    let snap = ctx.fields.snap;
    let at = what.at / snap;
    let at = vec3(round(at.x), round(at.y), round(at.z)) * snap;
    put(ctx, #{ model: what.model, at: [at.x, at.y, at.z], yaw: 0.0, parts: #{ "Box Collider": #{} } });
}

fn on_change(ctx, what) {
    if type_of(what) != "map" { return; }
    // Every component is changed in the same way.
    if what.id.has_component(what.component) { what.id.set_component(what.component, what.settings); }
    else { what.id.add_component(what.component, what.settings); }
}

fn on_remove(ctx, id) { if ctx.exists(id) { id.destroy(); } }

fn on_save(ctx, x) {
    let all = [];
    for id in ctx.state.things {
        if !ctx.exists(id) { continue; }
        let parts = #{};
        for name in ["Box Collider", "Rigidbody", "Light"] {
            if id.has_component(name) { parts[name] = id.component_settings(name); }
        }
        let at = id.position;
        all.push(#{ model: id.model, at: [at.x, at.y, at.z], yaw: id.yaw, parts: parts });
    }
    ctx.save("level", all);
}

fn on_load(ctx, x) {
    for id in ctx.state.things { if ctx.exists(id) { id.destroy(); } }
    ctx.state.things = [];
    for thing in ctx.load("level", []) { put(ctx, thing); }
}
```
