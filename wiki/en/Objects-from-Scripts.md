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
| `ctx.instantiate(prefab, point)` | at a `vec3`, or where the object with that id is |
| `ctx.instantiate(prefab, point, rotation)` | the rotation is `vec3` angles or a `quat` |
| `ctx.instantiate(prefab, point, rotation, parent)` | and inside another object |

The new object's `awake` and `on_enable` run right inside `instantiate`, `start` before its first `update`.

A prefab is chosen with an `asset("prefab")` field or named by its path: `"Prefabs/Bullet"`.

### How many can be created

To make creating free, the engine prepares instances when the game starts: 64 of a simple prefab, 32, 16 or 8 of larger ones. A destroyed object goes back to the stock. If you need more, say so:

```rust
fn prefabs() { #{ "Prefabs/Bullet": 300 } }

fn update(ctx) {
    if ctx.prefabs_left("Prefabs/Bullet") > 0 {
        ctx.instantiate("Prefabs/Bullet", ctx.position);
    }
}
```

When the stock is empty, `instantiate` returns `-1` and warns in the Console once. 2000 instances of one prefab is the most.

The prefab's name must be known before the start: a field, a text in quotes or `fn prefabs()`. It cannot be put together from pieces while the game runs.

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
