[[Русский|Физика-в-скриптах]] · **English**

There are four ways to move an object. Choose one.

| What it is | What moves it | What it needs |
| --- | --- | --- |
| Scenery, a platform | `ctx.position`, `ctx.x`, `ctx.translate(…)` | nothing |
| A ball, a crate, a simple hero | `ctx.velocity`, `ctx.vx` or forces | a Rigidbody |
| A character with steps and slopes | `ctx.simple_move` | a Character Controller |
| An enemy that walks round walls | `ctx.go_to(…)` | a NavMesh Agent |

On an object with a Rigidbody, writing `ctx.position` is a teleport. Move it with its velocity.

## Velocity and forces

```rust
fn update(ctx) {
    ctx.vx = ctx.input_x * 4.0;                       // an exact speed
    if ctx.pressed.jump { ctx.add_impulse(vec3(0, 5, 0)); }   // one push
    ctx.add_force(vec3(0, 0, 10));                    // pull every tick, newtons
}
```

| Call | What it does |
| --- | --- |
| `ctx.add_force(f)` | a force: call it every tick |
| `ctx.add_impulse(f)`, `ctx.add_impulse_at(f, point)` | a hit: once; the second one also spins the body |
| `ctx.add_force(f, "velocity")` | a hit that ignores mass; also `"force"`, `"impulse"`, `"acceleration"` |
| `ctx.add_torque(f)` | spin it |
| `other.add_explosion(force, center, radius)` | push away from the centre, weaker further off |

A body turns only if **Rotation** is on (or `ctx.freeze_rotation = false`). It is on for new bodies. Turn it off for a hero that walks by velocity, or set `ctx.freeze_rotation = true`, or he will fall over.

## Properties of a body

`ctx.mass`, `ctx.gravity_scale` (0: does not fall), `ctx.damping`, `ctx.friction`, `ctx.bounciness`, `ctx.trigger`, `ctx.angular_velocity`. `ctx.kinematic = true` freezes the body: only the script moves it, yet it pushes others. What lies on it rides along: move a lift or a platform with `ctx.position` a little every tick. More than a metre in one tick is a jump to another place and carries nobody.

## Friction and bounciness

Every collider has its own friction and bounciness, and when two touch the two numbers become one. How is chosen with **Combine** in the Inspector: average, minimum, multiply or maximum. If the two are set differently, the one later in this list counts. A ball of bounciness 1 on a floor of 0 with “average” keeps half of its speed; to let it bounce without losses choose “Maximum” for the ball.

Friction may be more than 1, up to 100: a box with friction 2 stays on a slope of 60°. In scripts the fields are `friction_combine` and `bounce_combine`: `id.set_component("Box Collider", #{ friction_combine: "maximum" })`.

New colliders get “Average”. Those saved before have “As Before”: the square root of the product for friction, the smaller one for bounciness.

## Sleep

A heap in which nobody is faster than 0.1 m/s for half a second falls asleep as a whole and costs nothing any more. Whatever touches it wakes it: a hit, a force, a new speed, a support that was moved or taken away, a wall that comes near. Scripts need not think of it, and `on_collision_stay` is called for sleepers as usual. Bodies on a moving lift do not sleep.

Bodies on joints sleep together: a ragdoll, a chain on the floor, a load on a hook. They stay awake while the motor of a joint turns at a speed it was given. The joint wakes them as well: when it changed, broke, was added or taken away. A door or a wheel that turns slowly on its joint stops when there is next to no energy left in it, as in Unity.

## A body of several colliders

A collider on a child without a Rigidbody of its own is a part of the nearest Rigidbody above it. That is how a chair, a dumbbell or a car is put together: the Rigidbody on the root, boxes on the children.

- The mass is spread by volume over all of the colliders, and the body turns around their common centre of mass. Triggers and Mesh Colliders weigh nothing.
- Give a part another parent, switch it off or take its collider away, and the body changes in the same tick.
- A child with a Rigidbody of its own is a body of its own. Tie them with a joint if you need to.
- `on_collision_enter`, `on_trigger_enter` and the others are called on the part and on the object with the Rigidbody. A ray answers with the id of the part.
- The parts of a kinematic body go along with it. Under a Character Controller they are hit zones and are not in its way.

## Rays

```rust
fn update(ctx) {
    let hit = ctx.raycast(ctx.position, ctx.forward, 20.0);
    if hit != () {
        print(`${hit.id.name}: ${hit.distance} m, at ${hit.point}`);
        ctx.draw_line(ctx.position, hit.point, color(1, 0, 0));
        if hit.id.tag == "enemy" { hit.id.send("on_hit", 1); }
    }
    let floor = ctx.raycast(ctx.position, vec3(0, -1, 0), 0.6);
    ctx.state.grounded = floor != ();
}
```

| Call | Answer |
| --- | --- |
| `ctx.raycast(from, direction, length)` | the first hit `#{id, point, normal, distance}` or `()` |
| `ctx.raycast_many(from, directions, length)` | hundreds of rays at once, about five times cheaper than one by one, see below |
| `ctx.raycast_all(…)` | every hit, nearest first, up to 64 |
| `ctx.sphere_cast(from, radius, direction, length)` | a thick ray |
| `ctx.overlap_sphere(center, radius)` | a list of ids of objects near |
| `ctx.can_see(id)` | nothing stands in between |

Settings may come last: `#{ layers: 2, triggers: false, ignore: id }`. A ray leaves out the script's own object by itself; `raycast`, `raycast_all` and `mouse_hit` also leave out a collider they start inside of, so a camera inside the player does not get in their way.

Many rays at once are given as lists. Each `floats` holds three numbers a ray: the starts in one, the directions in the other. The answer is lists too: `ids` (`-1` for nobody), `distances` (`-1`), `points` and `normals` with three numbers each.

```rust
fn start(ctx) {
    ctx.state.from = floats(64 * 3);
    ctx.state.ways = floats(64 * 3);
}

fn update(ctx) {
    let from = ctx.state.from;
    let ways = ctx.state.ways;
    for at in 0..64 {
        let way = euler(0, at * 360.0 / 64, 0) * vec3(0, 0, 1);
        from[at * 3] = ctx.x; from[at * 3 + 1] = ctx.y; from[at * 3 + 2] = ctx.z;
        ways[at * 3] = way.x; ways[at * 3 + 2] = way.z;
    }
    let hits = ctx.raycast_many(from, ways, 30.0, #{ triggers: false });
    for at in 0..64 {
        if hits.ids[at] != -1 && hits.distances[at] < 2.0 { ctx.state.near = hits.ids[at]; }
    }
}
```

## A hit

```rust
fn on_collision_enter(ctx, other) {
    let hit = ctx.contact;                            // (): they no longer touch
    if hit != () && hit.velocity.length > 5.0 {
        print(`a hard hit on ${other.name} at ${hit.point}`);
        ctx.play_one_shot(0.8);
    }
}
```

`hit.normal` points from the other object to ours, `hit.velocity` is the speed the objects met at, before they bounced. Mass times speed is how hard the hit is: `other.mass * hit.velocity.length`.

## A character

Take away the collider and the Rigidbody, add **Physics › Character Controller**.

```rust
fn fields() { #{ speed: 4.0, jump: 5.0 } }

fn start(ctx) { ctx.state.up = 0.0; }

fn update(ctx) {
    // A jump of our own: ctx.move moves by exactly this much in a tick.
    if ctx.is_grounded {
        ctx.state.up = if ctx.pressed.jump { ctx.fields.jump } else { -1.0 };
    } else {
        ctx.state.up -= 9.81 * ctx.dt;
    }
    let speed = vec3(ctx.input_x, 0, ctx.input_z) * ctx.fields.speed;
    speed.y = ctx.state.up;
    ctx.move = speed * ctx.dt;
}
```

Without a jump one line is enough, gravity is inside:

```rust
fn update(ctx) {
    ctx.simple_move = vec3(ctx.input_x, 0, ctx.input_z) * 4.0;
}
```

### Down a slope

While the Snap Distance reaches the floor, the character walks down slopes and steps without leaving them, and `ctx.is_grounded` stays `true`. It does nothing in a jump or a fall. New controllers have 0.3 m, those of scenes saved before have 0: turn it on in the Inspector or in a script:

```rust
fn start(ctx) { ctx.controller_snap = 0.4; }
```

### Crouching

The height of the capsule changes at any time, and the feet stay where they are. Before standing up, ask whether there is room above:

```rust
fn update(ctx) {
    if ctx.key("Ctrl") {
        ctx.controller_height = 1.0;
    } else if ctx.controller_height < 1.8 && ctx.controller_fits(1.8) {
        ctx.controller_height = 1.8;
    }
}
```

Lower the camera and the model yourself. Colliders under the character, such as parts to be hit on its bones, do not get in its way.

## An enemy that finds its way

Add **Navigation › NavMesh Agent** to the enemy. The engine finds the floor and walls itself from colliders that do not move, when the game starts.

```rust
fn update(ctx) {
    let player = ctx.find("Player");
    if player != -1 { ctx.destination = player; }
    if ctx.has_path && ctx.remaining_distance < 1.5 {
        ctx.globals.status = "Got you!";
    }
}
```

`ctx.destination` takes an object's id, a point, or `()` to stop. `ctx.go_to(player)` and `ctx.stop()` do the same.

### When the level changes during the game

The mesh agents walk on does not change by itself. When a script built the level, moved a wall or dug a hole, build it again:

```rust
fn start(ctx) {
    ctx.build_nav_mesh("on_ready");                            // all of it
}

fn on_ready(ctx, done) {
    ctx.destination = vec3(5, 0, 5);
}

fn open_gate(ctx, gate) {
    gate.active = false;
    ctx.build_nav_mesh(gate.position, vec3(6, 4, 6));          // only around the gate
}
```

| Call | What it does |
| --- | --- |
| `ctx.build_nav_mesh()` | build the whole mesh again |
| `ctx.build_nav_mesh(centre, size)` | only inside a box; its height does not matter |
| `"function"` as the last | call it when the mesh is ready |

The mesh is built in the background, and agents walk on the old one until it is ready. Those on their way find a new one by themselves. The call returns the work: `build.done` becomes `true` when it is over.

An agent may be made before there is a mesh and be given its `destination` at once: it starts by itself when the mesh is built. When there is none and nobody builds it, the Console says so once.

It takes colliders that stand still where they are now, meshes from `ctx.collider_mesh` among them: there is no need to wait for `ctx.collider_ready`. The front of triangles is floor, a steep one of either side is a wall. A mesh of a script without a collider does not count. A passage has to be about a third wider than two radii of the agent.

## A car

A body with a Rigidbody, and inside it four empty objects with a **Wheel Collider**. The script is on the body:

```rust
fn update(ctx) {
    ctx.motor_torque = -ctx.input_z * 400.0;
    ctx.steer_angle = ctx.input_x * 25.0;
    ctx.brake_torque = if ctx.input.jump > 0.5 { 800.0 } else { 0.0 };
}
```

The motor turns the wheels with **Driven** checked, the steering turns those with **Steered** checked: more than zero is to the right. The car drives forward along its own +Z axis. The brake holds it on a slope too, as long as the tires grip; without it the car rolls down.

What each collider and joint can do: [[Physics Components|Components-Physics]].
