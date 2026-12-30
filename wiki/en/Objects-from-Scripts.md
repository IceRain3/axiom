[[Русский|Объекты-из-скрипта]] · **English**

## An id is an object

Any other object is its id in a script. An id can do what `ctx` can:

```rust
fn start(ctx) {
    let enemy = ctx.find("Enemy");
    if enemy == -1 { return; }           // not found
    enemy.y += 1.0;
    enemy.color = color(1.0, 0.0, 0.0);
    enemy.look_at(ctx.id);
    print(enemy.name + " is " + ctx.distance_to(enemy) + " m away");
}
```

Scripts called after this one see the changes at once.

## Creating an object (Instantiate)

Make a prefab: drag the object from the Hierarchy into the Project window. Then:

```rust
// Scripts/Gun.rhai
fn fields() { #{ bullet: asset("prefab") } }

fn update(ctx) {
    if ctx.pressed.fire {
        let at = ctx.position + ctx.forward;
        let bullet = ctx.instantiate(ctx.fields.bullet, at, ctx.orientation);
        if bullet != -1 {
            bullet.velocity = ctx.forward * 20.0;
            bullet.destroy(3.0);         // goes away by itself in 3 seconds
        }
    }
}
```

| Call | What it does |
| --- | --- |
| `ctx.instantiate(prefab)` | at the place saved in the prefab |
| `ctx.instantiate(id)` | a copy of any object |
| `ctx.instantiate(prefab, point)` | at a `vec3`, or where the object with that id is |
| `ctx.instantiate(prefab, point, rotation)` | the rotation is `vec3` angles or a `quat` |
| `ctx.instantiate(prefab, point, rotation, parent)` | and inside another object |

The new object's `awake` and `on_enable` run right inside `instantiate`, `start` before its first `update`.

A prefab is chosen with an `asset("prefab")` field or named by its path: `"Prefabs/Bullet"`.

In place of the prefab there may be the id of any object: you get a copy of it. It has everything that is on it now: children, also those a script put inside, components, scripts with their fields, the material, the speed. The `ctx.state` of scripts begins anew. Without a point the copy stands where the original is.

### An empty object

`ctx.create_object("Name")` creates an object with nothing on it. A point and a parent may follow: `ctx.create_object("Name", point, parent)`.

### How many can be created

Nothing has to be counted beforehand. The engine prepares a stock in the background once the game runs, and more when the stock runs low. A destroyed object goes back to the stock. A game holds up to 100,000 objects, the stock among them; when they are used up, `instantiate` returns `-1`.

Some components have a limit of their own: up to 1024 particle systems and 512 Animators at once, for example. Only what is in the game now counts, the stock does not. When an instance does not fit in, `instantiate` returns `-1` too, and the Console names the prefab, the limit and the present number once. As soon as there is room, it works again. All the numbers are on the page [[Limitations]].

The first instance of a prefab that is named neither in a field, nor in quotes, nor in `fn prefabs()` is read from the disk in that very tick. With a large prefab that is a hitch. A prefab named in quotes or in a field does not hold up the start: its stock, 16 to 64 instances by its size, is prepared in the background from the first tick on. When it is needed sooner, the script waits for one instance only. When more than eight prefabs are named, as in a table of weapons, they share the stock and fewer of each are ready. When more are needed at once, a hint prepares them in the background:

```rust
fn start(ctx) {
    ctx.prepare_prefab("Prefabs/Bullet", 300);
}
```

`fn prefabs() { #{ "Prefabs/Bullet": 300 } }` prepares them before the start: that takes longer, but all is ready for the first tick. For a build of the game the name has to stand in a script in full somewhere: the file gets into the build by it.

When a file of a prefab is missing or broken — a model, a clip, a material, a picture, a sound or a script — the game begins without it: the Console names the prefab and the file, and `instantiate` gives an error. The editor does not build such a game.

### A reference to a destroyed object

The id of a destroyed object never becomes that of a new one. Using it gives the error `object … is not in the game: it was destroyed`. `ctx.exists(id)` tells beforehand.

## Components

Every component of the **Add Component** menu is added, changed and removed in the same way:

```rust
fn start(ctx) {
    let lamp = ctx.create_object("Lamp", vec3(0, 3, 0));
    lamp.model = "Sphere";
    lamp.add_component("Light", #{ intensity: 20.0, range: 8.0 });
    lamp.set_component("Light", #{ range: 12.0 });
    print(lamp.component_settings("Light").intensity);
    lamp.enable_component("Light", false);
    lamp.remove_component("Light");
}
```

| Call | What it does |
| --- | --- |
| `add_component(name, #{ fields })` | add it; the fields may be left out |
| `set_component(name, #{ fields })` | change the fields that are named, the others stay |
| `component_settings(name)` | all fields as they are now; `()`: there is no such component |
| `enable_component(name, yes/no)`, `component_enabled(name)` | switch it off and on; it keeps its settings |
| `remove_component(name)`, `has_component(name)` | remove it; whether it is there |

The name is that of the menu: `"Rigidbody"`, `"Box Collider"`, `"Audio Source"`, `"NavMesh Agent"`, `"Image"`. Spaces and capitals do not matter. A script goes by its path: `"Scripts/Door.rhai"`, and its fields are `ctx.fields`. Fields are named as in the scene file; `print(id.component_settings("Light"))` shows them. A collider without a size takes that of the object with its `scale`, so set the scale first. Colliders have `size` or `radius`, `height`, `center`, `friction`, `bounciness`, `trigger`, `layers`, `mask`. A Mesh Collider takes the model the object has now, or the file in the field `mesh`, which may be `"Cube"` as well. Without a mesh the console warns.

A joint or a constant force adds a Rigidbody by itself. A new Rigidbody turns, with an angular damping of 0.05; for one that does not, `add_component("Rigidbody", #{ rotate: false })`. A Rigidbody on an object with a model gets a box of the size of the object; without a model and a collider it touches nothing and falls through the floor until it, or a child of it, has a collider. Not to be added from code: Terrain Collider, Audio Reverb Zone, the listener and filters of sound, Animation, Mesh Filter, Mesh Renderer, materials of the parts of a mesh. Instead of a Mesh Filter set `id.model`, instead of an Animation take an Animator and `add_animation`.

The field `loop` of an Audio Source is a word of the language of scripts, so write `looping`: `add_component("Audio Source", #{ looping: true })`. It is read as `component_settings("Audio Source")["loop"]`.

When a number is out of its limits, the error names the field, the limits and the number. A component that is switched off does not get into a copy of the object.

A restart of the scene brings everything back as it was at the start.

## Model, material, sound

| Field | What it takes |
| --- | --- |
| `id.model` | the file of a model or a simple shape: `"Cube"`, `"Sphere"`, `"Cylinder"`, `"Capsule"`, `"Plane"`, `"Quad"`, `"Circle"` |
| `id.material` | an `.amat` file or a picture: `"Images/wall.png"` |
| `id.clip` | a sound file; it is heard from the next `play_sound()` |

`()` brings the object's own back. The file is read in the background, and until then the object looks as before. The material works on a mesh of a script and on a model with bones too. The collider does not change with the model.

## A second scene on top of the first

```rust
fn start(ctx) {
    ctx.state.cave = ctx.add_scene("Scenes/Cave", vec3(100, 0, 0), "entered");
}

fn update(ctx) {
    let cave = ctx.state.cave;
    if !cave.ready && cave.error == () { ctx.globals.status = `${cave.progress * 100.0}%`; }
}

fn entered(ctx, root) {
    print(root.name + ": " + root.children.len());
    ctx.after(60.0, "leave");
}

fn leave(ctx) { ctx.state.cave.unload(); }
```

All objects of the scene stand under a new one: `root`. It can be moved. The scripts of that scene run, `ctx.globals` is shared. `unload()` takes it away and gives the memory back. One scene can be loaded several times. The main camera and the sky stay those of the first scene. Navigation agents need a new mesh after loading: `ctx.build_nav_mesh()`.

Finished examples: [[Object Examples|Object-Examples]].

## Destroying and switching off

```rust
fn on_enter(ctx, other) {
    other.active = false;       // SetActive(false): hide it with its children
    ctx.destroy(0.5);           // Destroy(gameObject, 0.5f)
}
```

- `other.destroy()` or `ctx.destroy = true`: at the end of the step, together with its children.
- `other.active = true` brings a switched-off object back. While it is off, its scripts, physics and sound stop, it is not drawn and `find` does not see it, but its id keeps working.
- To switch an object off before the game, use the checkbox left of its name in the Inspector.
- `ctx.exists(id)` tells whether an object has not been destroyed.

## Parents and children

```rust
fn start(ctx) {
    let hand = ctx.child("Hand");           // a child by name, at any depth
    for id in ctx.children { print(id.name); }
    let sword = ctx.find("Sword");
    if hand != -1 && sword != -1 {
        sword.parent = hand;                // its place in the world stays
        sword.local_position = vec3(0, 0, 0);
    }
    ctx.parent = -1;                        // take it out of its parent
}
```

## Finding

| Call | Answer |
| --- | --- |
| `ctx.find("Name")`, `ctx.find_all("Name")` | an id or `-1`; a list of ids |
| `ctx.find_tag("enemy")`, `ctx.find_all_tag("enemy")` | by tag; the tag is written in the Inspector under the name |
| `ctx.find_script("Boss")`, `ctx.find_all_scripts("Boss")` | who has the script |
| `ctx.overlap_sphere(point, radius)` | whose colliders are near |

There is no need to search every tick: find it in `start` and keep it in `ctx.state`.

How to talk to other scripts: [[Scripts Together|Scripts-Together]].
