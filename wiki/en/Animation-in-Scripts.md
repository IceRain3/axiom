[[Русский|Анимация-в-скриптах]] · **English**

# Animation in Scripts

An Animator plays its main clip on the whole body. A script changes clips by name:

```rust
fn update(ctx) {
    let runs = ctx.velocity.length > 0.5;
    ctx.play_animation(if runs { "Run" } else { "Idle" }, 0.2);   // go over within 0.2 seconds
    ctx.animation_speed = if ctx.key("Shift") { 1.5 } else { 1.0 };
}
```

Calling it again for the clip that plays already changes nothing. One that has ended stays on its last frame, even when it is asked for on every tick. `restart: true` begins it again:

```rust
if ctx.state.dead {
    ctx.play_animation("Death", 0.1, #{ looping: false });   // falls and lies
}
```

`ctx.animation` tells what plays now: the name `clip`, the seconds `time` and `duration`, `playing` for not over yet, `fading` for going over from another clip. Without an Animator it is `()`.

```rust
let now = ctx.animation;
if now.clip == "Hit" && !now.playing { ctx.play_animation("Idle", 0.2); }
```

When there is no such clip, the **Console** names those like it, once.

Instead of a script a [[graph of states|State-Graph]] can switch the clips: the script then only sets the speed and things like a blow.

## Layers: reloading on the run

A layer plays a clip of its own on some of the bones over what is below. Layers are set in the Animator section of the Inspector or by a script:

```rust
fn start(ctx) {
    ctx.set_animation_layer("Upper", #{ bones: ["Spine"] });      // Spine and all under it
    ctx.set_animation_layer("Recoil", #{ bones: ["Spine"], additive: true, weight: 0.7 });
}

fn update(ctx) {
    if ctx.key_down("R") { ctx.play_animation("Reload", 0.15, #{ layer: "Upper", speed: 1.2 }); }
    if ctx.key_down("F") { ctx.play_animation("Shoot", 0.0, #{ layer: "Recoil", restart: true }); }

    let upper = ctx.animation_layer("Upper");
    ctx.state.reloads = upper != () && upper.playing;
}
```

- `bones`: names of bones or paths to them. None for the whole body. A layer moves only the bones its clip has.
- `weight`: from 0 to 1.
- `additive: true`: the motion of the clip since its first frame is added to the pose below: recoil, breathing, leaning.
- A clip of a layer plays once, unless **Loop** is on in the clip itself; then the bones go back smoothly to what is below, within the time that was given for the start. `looping: true` repeats it, `hold: true` keeps the last pose, `stop_animation("Upper", 0.2)` takes it away.
- `restart: true` begins the clip again even while it plays: for a burst of shots. `time` is the second to begin at.

An Animator has up to 32 layers. Layers made by a script are gone when the game restarts.

To correct a pose or a grip in a clip itself, use the [[Animation window|Animation-Window]].

## Root motion

Usually a script moves the object and the clip walks on the spot. When the clip itself goes somewhere (a roll, a dash, a step in a stance, a turn by 90°), turn **Root motion** on at the Animator. The way and the turn of the clip then move the object itself, and it does not jump back when the clip repeats.

- With a Character Controller the character is stopped by walls. As usual it is a script that lets it fall: `ctx.simple_move = vec3(0, 0, 0)`.
- A Rigidbody goes at the speed of the clip, gravity moves it up and down.
- What counts is what the topmost bone does that goes anywhere, usually the hips. Heights and leaning stay in the pose. Swaying by less than 5 cm does not count.
- In transitions and mixes the ways are mixed like the poses. Layers do not move the object.

It is off by default.

## Events on a frame: steps, a blow, a shell

Put an event on the clip in the [[Animation window|Animation-Window]]: a name and, if you need one, a value. When the clip comes to it, `on_animation_event` is called in the scripts on the object of the Animator and on every object above it:

```rust
fn on_animation_event(ctx, event) {
    if event.name == "step" { ctx.child(event.value).play_one_shot(); }   // the value is "FootL" or "FootR"
    if event.name == "hit" && event.clip == "Sword" { strike(ctx); }
}
```

`event` has `name`, `value` (a text, a number, `true`/`false` or `()`), `clip`, `time`, `layer` (`()` for the main clip) and `object`, the object of the Animator.

An event comes once in each pass of the clip: at a high speed, backwards and when frames were lost too. A clip that is being left for another one tells nothing any more, nor does a layer of weight 0.

## Another model on the same skeleton

`model` puts clothes, armour or another character with the same bones on an object. The new model finds the bones by their names and moves instead of the old one; the clip goes on:

```rust
fn wear(ctx, file) {
    let body = ctx.child("Body");             // the object with the model
    if body != -1 { body.model = file; }      // "Hero/armor.json"; () brings its own back
}
```

The file is read in the background; until then the old model is seen. When the object has no such bones, the console names the file and the first bone that is missing, and the model stands in the pose it was made in.

## Clips while the game runs

The clips of all weapons need not be in one Animator. Add those you need when a weapon is taken:

```rust
fn take(ctx, weapon) {
    // The file is read in the background, without a stutter
    ctx.add_animation(`Weapons/${weapon}/Reload`);
}

fn reload(ctx, weapon) {
    // Clips of different weapons have one name: name the file
    ctx.play_animation(`Weapons/${weapon}/Reload`, 0.1, #{ layer: "Upper" });
}
```

A clip that is still being read plays by itself once it is there. One file takes memory once, however many objects have it. The number of clips is not limited; all together they take up to 1 GiB.

A build does not see a path put together from parts: name the folder `Weapons` in the build settings. See [[Building a Game|Building-a-Game]].
