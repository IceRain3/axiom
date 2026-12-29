[[Русский|Векторы-и-математика]] · **English**

## vec3

```rust
fn update(ctx) {
    let step = vec3(ctx.input_x, 0, ctx.input_z) * 4.0 * ctx.dt;
    ctx.position += step;
    if step.length > 0.0 { ctx.forward = step; }     // look where we go
    let up = vec3(0, 1, 0);
    let half = (ctx.position + up * 2.0) / 2.0;
    ctx.state.height = half.y;                       // or half[1]
}
```

`+`, `-`, `*`, `/` and `==` work. A list `[1, 2, 3]` fits anywhere `vec3(1, 2, 3)` does.

| What | In Unity |
| --- | --- |
| `v.length`, `v.normalized` | `magnitude`, `normalized` |
| `v.flat` | the same vector with `y = 0` |
| `distance(a, b)`, `dot(a, b)`, `cross(a, b)`, `angle(a, b)` | `Vector3.Distance`, `Dot`, `Cross`, `Angle` |
| `normalize(v)`, `clamp_length(v, 5)` | `Normalize`, `ClampMagnitude` |
| `reflect(v, normal)`, `project(v, onto)`, `project_on_plane(v, normal)` | `Reflect`, `Project`, `ProjectOnPlane` |

## Directions

`ctx.forward`, `ctx.right`, `ctx.up` are the ways the object faces. The front is the Z axis (the blue arrow); for cameras and lights it is the opposite way: where they look and shine. `ctx.forward = vec3(…)` turns the object.

Turning a camera around its own Z axis tilts the picture: `camera.rotate(vec3(0, 0, 5))`.

`ctx.to_world(point)` takes a point of the object to the world, `ctx.to_local(point)` back. For directions there are `ctx.direction_to_world` and `ctx.direction_to_local`.

## Rotations

```rust
fn update(ctx) {
    ctx.rotate(vec3(0, 90, 0) * ctx.dt);          // about its own axes, degrees a second
    let enemy = ctx.find("Enemy");
    if enemy != -1 {
        let goal = look_rotation(ctx.direction_to(enemy));
        ctx.orientation = move_towards(ctx.orientation, goal, 180.0 * ctx.dt);
    }
}
```

| Property | What it is |
| --- | --- |
| `ctx.yaw` | the turn about Y in degrees from how it stands in the scene |
| `ctx.rotation` | three angles in degrees, as in the Inspector |
| `ctx.orientation` | a quaternion |

Quaternions: `euler(x, y, z)`, `angle_axis(degrees, axis)`, `look_rotation(direction)`, `slerp(a, b, t)`, `angle(a, b)`; `a * b` adds rotations, `q * v` turns a vector, `q.inverse` and `q.euler` are the inverse and the angles.

## Numbers

| Function | What it does |
| --- | --- |
| `lerp(a, b, t)` | between `a` and `b`: numbers, `vec3`, colours, rotations |
| `move_towards(a, b, step)` | closer to `b` by at most a step |
| `smooth_damp(a, b, speed, time, dt)` | catch up smoothly; returns `[value, speed]` |
| `clamp(x, 0, 10)`, `clamp01(x)` | keep within bounds |
| `remap(x, 0, 10, 100, 200)`, `inverse_lerp(a, b, x)` | from one range to another |
| `smoothstep(a, b, x)` | a smooth way from 0 to 1 |
| `lerp_angle`, `move_towards_angle`, `delta_angle(a, b)` | the same for angles, through 360 |
| `repeat(x, 5)`, `ping_pong(x, 5)` | round and round, back and forth |
| `noise(x, y)` | smooth noise from 0 to 1 |

From the language: `abs`, `min`, `max`, `sqrt`, `floor`, `ceiling`, `round`, `sin`, `cos`, `tan`, `atan(y, x)`, `to_int`, `to_float`. `sin` and the others use radians: `degrees.to_radians()`, `radians.to_degrees()`.

## Random

```rust
fn start(ctx) {
    let half = random();                       // from 0 to 1
    let size = random(0.5, 2.0);
    let dice = random_int(1, 6);               // both ends count
    let name = random_of(["Goblin", "Orc"]);
    let around = random_in_circle() * 5.0;     // a point on the ground within 5
    ctx.position += around;
    print(`${name}: ${dice}, ${size}, ${half}`);
}
```

There are also `random_in_sphere()`, `random_direction()` and `random_seed(7)`, which makes the numbers repeat.

### The order of angles

Three angles are put together as in Unity: the tilt around Z first, then X, then Y. So a camera with `vec3(-30, 45, 0)` looks up and aside, and its horizon stays level. The Inspector, scripts and animations read angles the same way.

> The order used to be another one: X came last, and such a camera tilted the horizon. Old scenes, prefabs and clips are worked out anew when they are opened and look the same, but the Inspector shows other numbers for objects with two angles or more. A turn around one axis is as it was. In scripts look at the places that set two or three angles at once: `ctx.rotation = vec3(-30, 45, 0)`, `euler(x, y, z)`. The former rotation is `euler(x, 0, 0) * euler(0, y, 0) * euler(0, 0, z)`.

## Colours

`color(1, 0.5, 0)`, `color("#ff8000")`, `hsv(0.1, 1, 1)`. The parts are `c.r`, `c.g`, `c.b`, `c.a`. `ctx.color` multiplies the material's colour, so it shows best on white.

`"#rrggbb"` is a colour as screens and picture editors have it: `"#808080"` looks like grey 128 both on an object and on a button. The numbers of `color(r, g, b)` are amounts of light for objects, lights and fog: `color(0.5, 0.5, 0.5)` is 188 on the screen, and 128 in the interface. A field of a script with the colour `"#rrggbb"` keeps the amount of light, for objects.

> The code of a colour used to be taken as amounts of light for objects and looked lighter. Old scripts with `"#rrggbb"` for objects get darker, which is as it was meant. The former look of `"#808080"` is `color(0.5, 0.5, 0.5)`. The interface has not changed.
