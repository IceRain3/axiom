[[Русский|Поля-в-инспекторе]] · **English**

`fn fields()` lists what the Inspector shows, like `public` fields in Unity. Each object has its own values. The script reads them as `ctx.fields.name`.

```rust
fn fields() {
    #{
        speed: 5.0,                              // a number
        lives: 3,                                // a whole number
        can_fly: false,                          // a checkbox
        title: "Hero",                           // text
        offset: vec3(0.0, 2.0, 0.0),             // a vector
        tint: color(1.0, 0.5, 0.0),              // a colour
        target: object(),                        // an object of the scene
        hit_sound: asset("sound"),               // a project file
        mode: choice("walk", ["walk", "run"]),   // a list
        power: slider(0.5, 0.0, 1.0),            // a slider
        stats: data("EnemyStats"),               // a data asset
    }
}

fn update(ctx) {
    let f = ctx.fields;
    if f.target != -1 && f.mode == "run" {
        ctx.look_at(f.target);
        ctx.position += ctx.forward * f.speed * f.power * ctx.dt;
    }
}
```

| We write | The script gets |
| --- | --- |
| `5.0`, `3`, `true`, `"text"` | the same |
| `vec3(x, y, z)` | a `vec3`: `f.offset.y` or `f.offset[1]` |
| `color(r, g, b)` or `color(r, g, b, a)` | a colour: `f.tint.r`, numbers from 0 to 1 |
| `object()` | an object's id, `-1` if none is chosen: [[Objects from Scripts|Objects-from-Scripts]] |
| `asset("sound")` | the path of a file, `""` if none is chosen |
| `choice("a", ["a", "b"])` | the chosen text |
| `slider(0.5, 0.0, 1.0)` | a number |
| `data("Script")` | a map of values, `()` if none is chosen |

Kinds of files for `asset`: `sound`, `image`, `prefab`, `material`, `script`, `data`, `model`, `any`. The field gives a **path**. A prefab is created from it: `ctx.instantiate(ctx.fields.bullet, ctx.position)`. Changing a sound or a picture by its path from a script is not possible yet: the Audio Source component plays the sound.

`move_speed` becomes «Move Speed» in the Inspector. There can be up to 64 fields.

## Data assets

This is Unity's ScriptableObject: settings in a file of their own, shared by many objects. Change the file and every goblin changes.

**1.** A script that has only fields:

```rust
// Scripts/Data/EnemyStats.rhai
fn fields() {
    #{
        name: "Goblin",
        hp: 10,
        speed: 2.5,
    }
}
```

**2.** Select it in the Project window and press **Create Data Asset** in the Inspector. `Data/EnemyStats.adata` appears with values you can change.

**3.** The enemy's script asks for such an asset:

```rust
// Scripts/Enemy.rhai
fn fields() { #{ stats: data("EnemyStats") } }

fn start(ctx) {
    let stats = ctx.fields.stats;
    if stats != () {
        ctx.state.hp = stats.hp;
        print(stats.name + ": " + stats.hp);
    }
}
```

Assets are only read: the game cannot change them.
