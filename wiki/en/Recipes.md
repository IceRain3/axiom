[[Русский|Рецепты]] · **English**

Ready scripts. Copy one into a new `.rhai` and put it on an object.

## Movement

### Walk and look where you go

```rust
fn fields() { #{ speed: 4.0 } }

fn update(ctx) {
    let way = vec3(ctx.input_x, 0, ctx.input_z);
    if way.length > 0.0 {
        ctx.position += way * ctx.fields.speed * ctx.dt;
        let goal = look_rotation(way);
        ctx.orientation = move_towards(ctx.orientation, goal, 720.0 * ctx.dt);
    }
}
```

### A platform back and forth

```rust
fn fields() { #{ path: vec3(3.0, 0.0, 0.0), seconds: 4.0 } }

fn start(ctx) { ctx.state.from = ctx.position; }

fn update(ctx) {
    let part = ping_pong(ctx.time / ctx.fields.seconds * 2.0, 1.0);
    ctx.position = ctx.state.from + ctx.fields.path * smoothstep(0, 1, part);
}
```

### A camera behind the player

The script goes on the camera; drag the player into the **Target** field:

```rust
fn fields() { #{ target: object(), offset: vec3(0.0, 4.0, 7.0), time: 0.2 } }

fn start(ctx) { ctx.state.speed = vec3(); }

fn late_update(ctx) {
    let target = ctx.fields.target;
    if !ctx.exists(target) { return; }
    let goal = target.position + ctx.fields.offset;
    let step = smooth_damp(ctx.position, goal, ctx.state.speed, ctx.fields.time, ctx.dt);
    ctx.position = step[0];
    ctx.state.speed = step[1];
    ctx.look_at(target);
}
```

### First person

The player has a **Character Controller**; the camera is its child named `Camera`:

```rust
fn fields() { #{ speed: 5.0, mouse: 0.15 } }

fn start(ctx) {
    ctx.cursor_locked = true;
    ctx.cursor_visible = false;
    ctx.state.pitch = 0.0;
}

// Looking around in every frame: the mouse answers at once.
fn frame_update(ctx) {
    ctx.yaw -= ctx.mouse_dx * ctx.fields.mouse;
    ctx.state.pitch = clamp(ctx.state.pitch - ctx.mouse_dy * ctx.fields.mouse, -80, 80);
    let camera = ctx.child("Camera");
    if camera != -1 { camera.local_rotation = vec3(ctx.state.pitch, 0, 0); }
}

// Walking in every tick, with the physics.
fn update(ctx) {
    let camera = ctx.child("Camera");
    if camera != -1 {
        // Forward is where the camera looks.
        let way = camera.right * ctx.input_x - camera.forward.flat * ctx.input_z;
        ctx.simple_move = way * ctx.fields.speed;
    }
}
```

## Shooting

The bullet is a prefab: a sphere with a trigger collider and a Rigidbody without gravity.

```rust
// Scripts/Bullet.rhai
fn fields() { #{ speed: 20.0, damage: 1, boom: asset("prefab") } }

fn start(ctx) {
    ctx.velocity = ctx.forward * ctx.fields.speed;
    ctx.destroy(3.0);
}

fn on_enter(ctx, other) {
    if other == (ctx.state.owner ?? -1) { return; }
    other.send("on_hit", ctx.fields.damage);
    if ctx.fields.boom != "" { ctx.instantiate(ctx.fields.boom, ctx.position); }
    ctx.destroy();
}
```

```rust
// Scripts/Gun.rhai
fn fields() { #{ bullet: asset("prefab"), pause: 0.2 } }

fn update(ctx) {
    if ctx.input.fire > 0.5 && ctx.time >= (ctx.state.next ?? 0.0) {
        ctx.state.next = ctx.time + ctx.fields.pause;
        let bullet = ctx.instantiate(ctx.fields.bullet, ctx.position + ctx.forward, ctx.orientation);
        if bullet != -1 {
            let own = bullet.component("Bullet");
            if own != () { own.owner = ctx.id; }
        }
        ctx.play_one_shot();
    }
}
```

### An instant shot with a ray

```rust
fn update(ctx) {
    if ctx.pressed.fire {
        let hit = ctx.raycast(ctx.position, ctx.forward, 100.0);
        if hit != () {
            hit.id.send("on_hit", 1);
            if hit.id.dynamic { hit.id.add_impulse_at(ctx.forward * 3.0, hit.point); }
        }
    }
}
```

### An explosion

```rust
fn explode(ctx) {
    for id in ctx.overlap_sphere(ctx.position, 5.0) {
        if id.dynamic { id.add_explosion(8.0, ctx.position, 5.0); }
        id.send("on_hit", 2);
    }
    ctx.destroy();
}

fn start(ctx) { ctx.after(2.0, "explode"); }
```

## Rules of the game

### Health, and safety after a hit

```rust
// Scripts/Health.rhai
fn fields() { #{ hp: 3, safe_seconds: 1.0 } }

fn awake(ctx) {
    ctx.state.hp = ctx.fields.hp;
    ctx.state.safe = false;
}

fn on_hit(ctx, damage) {
    if ctx.state.safe { return; }
    ctx.state.hp -= damage;
    if ctx.state.hp <= 0 {
        ctx.broadcast("on_death", ctx.id);
        ctx.destroy();
        return;
    }
    ctx.state.safe = true;
    ctx.color = color(1, 0.3, 0.3);
    ctx.after(ctx.fields.safe_seconds, "recover");
}

fn recover(ctx) {
    ctx.state.safe = false;
    ctx.color = color(1, 1, 1);
}
```

### Enemies in waves

```rust
// Scripts/Waves.rhai
fn fields() { #{ enemy: asset("prefab"), radius: 8.0, pause: 5.0 } }

fn start(ctx) { ctx.run("wave"); }

fn wave(ctx, step) {
    for i in 0..(step + 2) {
        let at = ctx.position + random_in_circle().normalized * ctx.fields.radius;
        ctx.instantiate(ctx.fields.enemy, at);
    }
    ctx.globals.status = "Wave " + (step + 1);
    ctx.fields.pause
}
```

### A timer

```rust
fn fields() { #{ seconds: 60.0 } }

fn start(ctx) { ctx.after(ctx.fields.seconds, "time_out"); }

fn update(ctx) {
    let left = max(0.0, ctx.fields.seconds - ctx.time);
    ctx.globals.status = "Left: " + left.ceiling().to_int();
}

fn time_out(ctx) { ctx.broadcast("on_time_out"); }
```

### A door with a button

On the button, a trigger:

```rust
fn fields() { #{ door: object() } }

fn on_trigger_enter(ctx, other) {
    if ctx.fields.door != -1 { ctx.fields.door.send("on_open"); }
}
```

On the door:

```rust
fn start(ctx) { ctx.state.goal = ctx.position; }

fn on_open(ctx) { ctx.state.goal += vec3(0, 3, 0); }

fn update(ctx) {
    ctx.position = move_towards(ctx.position, ctx.state.goal, 2.0 * ctx.dt);
}
```

### Keeping the best score

```rust
fn start(ctx) { ctx.state.best = ctx.load("best", 0); }

fn on_death(ctx, who) {
    let score = ctx.globals.score ?? 0;
    if score > ctx.state.best { ctx.save("best", score); }
}
```

The file lies in the user's data folder, one for each game. The editor has its own, so trying things out does not spoil records.

### Keeping a big map

```rust
fn start(ctx) {
    ctx.state.map = ctx.load("map");
    if ctx.state.map == () { ctx.state.map = floats(200000); }
}

fn on_click(ctx) { ctx.save("map", ctx.state.map); }
```

Lists of `bytes`, `ints` and `floats` are saved whole, each to a binary file of its own in the folder `saves.lists`. The writing is done in the background. Lists and numbers saved in one tick get to the disk together: if the computer goes off in the middle, all stays as it was. Should the file `saves.json` be damaged, the game finds the lists by their files and takes the numbers from the copy before it, `saves.previous.json`. A list is read from the disk when it is asked for and takes no memory until then. Give the list itself: inside a map or an ordinary list it cannot be saved.

### The next level

```rust
fn on_trigger_enter(ctx, other) {
    if other.name == "Player" {
        ctx.globals.level = (ctx.globals.level ?? 1) + 1;   // comes along with us
        ctx.load_scene("Scenes/Level2");
    }
}
```

The level is the file `Scenes/Level2.ascene` in the project folder.

### A pause

```rust
fn fields() { #{ menu: object() } }

fn update(ctx) {
    if ctx.key_down("Escape") {
        let pause = ctx.time_scale > 0.0;
        ctx.time_scale = if pause { 0.0 } else { 1.0 };
        if ctx.fields.menu != -1 { ctx.fields.menu.active = pause; }
    }
}
```

During a pause `update` and buttons work, while physics, animation, timers and `ctx.dt` stand still.

## A weapon in the hands

Make the hands and the weapon children of the camera and turn In Front on for their root: the checkbox of the Mesh Renderer or a line of a script. All under the root is drawn before the world: at a wall the barrel does not go into it. A field of view of their own keeps the hands from being stretched by a wide one, and from changing while aiming. The light and the shadows of the world stay on them.

```rust
fn start(ctx) {
    ctx.in_front = true;          // this object and all its children
    let view = ctx.find("Main Camera");
    if view != -1 { view.front_fov = 55.0; }
}
```

Particles and lines are drawn in the world, with the usual angle: make a muzzle flash a mesh inside the weapon. Cast the ray of a shot from the camera, not from the barrel. If the shadow of the hands is in the way, choose None for the shadows in the Mesh Renderer. The part inside a wall gets dark in its shadow: switch Receives off there too. The Scene view shows such objects where they really are.

## A loading screen

`ctx.load_scene` gets the scene ready in the background, with its pictures, models and texts: this one goes on, and can show that something is loading. Calling it again with the same name changes nothing. If there is no such scene, the log has an error and `ctx.loading_scene` is `()` again.

```rust
// On the root of the loading screen: inside it is the picture "Spinner"
fn open_level(ctx, name) {
    ctx.load_scene(name);
    ctx.time_scale = 0.0;            // the world stands still, the interface lives
}

fn update(ctx) {
    let spinner = ctx.find("Spinner");
    if spinner != -1 { spinner.active = ctx.loading_scene != (); }
}
```

## A settings screen

Functions for the buttons, lists and sliders of a menu. There is nothing to save: the choice is remembered by itself.

```rust
fn on_fullscreen(ctx, button) { ctx.fullscreen = !ctx.fullscreen; }
fn on_vsync(ctx, button) { ctx.vsync = !ctx.vsync; }
fn on_shadows(ctx, level) { ctx.shadow_quality = level; }
fn on_textures(ctx, level) { ctx.texture_quality = level; }
fn on_reflections(ctx, level) { ctx.reflections = level; }
fn on_smooth(ctx, index) { ctx.antialiasing = [0, 2, 4, 8][index.to_int()]; }
fn on_volume(ctx, volume) { ctx.master_volume = volume; }
fn on_music(ctx, volume) { ctx.set_group_volume("music", volume); }
fn on_distance(ctx, metres) { ctx.shadow_distance = max(5.0, metres); }

// A dropdown: the number of the option from 0
fn on_limit(ctx, index) {
    let limits = [0, 30, 60, 144];
    ctx.fps_limit = limits[index.to_int()];
}

fn on_size(ctx, index) {
    let widths = [1280, 1920, 2560];
    let width = widths[index.to_int()];
    ctx.window_size = [width, width * 9 / 16];
}

// A clock and a frame counter on an object with a Text component
fn update(ctx) {
    let now = ctx.date;
    ctx.text = `${now.hour}:${now.minute}   ${round(ctx.fps)} FPS`;
}
```

To have a list or a slider show the earlier choice, give it its `value` when the menu opens: `slider.value = ctx.shadow_quality`.
