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
- What counts is the way of the hips or of a bone above them, the topmost that goes anywhere. Helper bones (IK goals, attachments) do not move the object. The avatar tells the hips; without one they are found by the bones the model hangs on. Another bone can be chosen under **Root bone**, like Root node in Unity.
- Heights and leaning stay in the pose. A clip that comes back to its place moves the object only when it went farther than 30 cm: the sway of the hips in a step or a blow stays in the pose.
- In transitions and mixes the ways are mixed like the poses. Layers do not move the object.

It is off by default.

## Hands, feet and the look: IK

`set_ik` puts a hand or a foot at a place over any clip; the elbow and the knee bend by themselves. A head turns to a place, but not farther than a neck lets it.

```rust
fn start(ctx) {
    ctx.state.grip = ctx.child("Gun/Grip");                      // an empty object on the handguard
}

fn update(ctx) {
    let grip = ctx.state.grip;
    if grip != -1 { ctx.set_ik("left_hand", #{ target: grip }); }  // holds it wherever the gun goes
    let enemy = ctx.find("Enemy");
    if enemy != -1 { ctx.set_ik("head", #{ target: enemy, weight: 0.8 }); }
    if ctx.key_down("R") { ctx.set_ik("left_hand", ()); }        // let go while reloading
}
```

- `target` is an object, the hand follows it by itself; `position` is a place in the world. `rotation` says how the hand is turned; without it that stays as in the clip.
- `weight` is 0 to 1: change it little by little, so that the hand does not jump.
- What was set stays until you change it or let go.
- The bones come from the [[avatar|Avatar]] or by their names. Farther than the arm is long the hand does not reach, the arm stretches out towards the place.

Feet on stairs while the character stands: a ray down from each foot, and the foot is put on what it finds.

```rust
fn late_update(ctx) {
    for side in ["left_foot", "right_foot"] {
        let foot = ctx.child(if side == "left_foot" { "Hips/LeftUpLeg/LeftLeg/LeftFoot" } else { "Hips/RightUpLeg/RightLeg/RightFoot" });
        if foot == -1 { continue; }
        let from = vec3(foot.position.x, ctx.position.y + 0.5, foot.position.z);
        let hit = ctx.raycast(from, vec3(0, -1, 0), 1.0);
        let stands = ctx.velocity.length < 0.2;
        ctx.set_ik(side, if hit == () || !stands { () } else { #{ position: hit.point + vec3(0, 0.08, 0) } });
    }
}
```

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

## Faces: a smile, a blink, speech

The shapes of a face (blend shapes, shape keys, morph targets) come with an FBX or glTF model. How much of a shape there is, from 0 to 1, is set in three places:

- in the Inspector: **Shapes (faces)** of the Skinned Mesh Renderer;
- in a clip: keys from the file of the model, or your own from the [[Animation window|Animation-Window]];
- in a script: `set_shape`.

```rust
fn update(ctx) {
    let head = ctx.child("Head");                 // the object with the mesh of the face
    if head == -1 { return; }
    let open = if ctx.key_down("T") { 1.0 } else { 0.0 };
    head.set_shape("MouthOpen", lerp(head.shape("MouthOpen"), open, 0.2));
}
```

`shape("Name")` tells how much of a shape there is now, or `()` when the mesh has none of that name. `set_shape` with an unknown name is an error that lists the names there are. While a clip changes a shape, the clip goes before the script. Shapes need no skeleton. Import models from before again: their shapes were left out.

## A clip changes colours, lights and what is on

Besides bones a clip can change of any object under the Animator, and of its own: whether it is on, the colour and the glow of its material, the brightness of its lamp, how solid an element of the interface is, the shapes of a face. Keys are made in the [[Animation window|Animation-Window]], among the values.

Between two clips and in layers values mix as poses do. Being on does not mix: the clip that counts for more than half decides. When no playing clip changes a value any more, it is again what it was before the clip. Scripts of an object a clip switches get `on_disable` and `on_enable` as always.

Objects a script put under the Animator while the game runs are found by their names, moved and changed the same way: a door from `create_object`, a prefab, a weapon that was picked up. When no clip moves them any more, they go back where they were. One that a script takes from under the Animator stays where the script puts it. Only additive layers and clips carried over from another skeleton do not act on them. For colour, light or being on, when there is nobody at a path of the clip, the Console says so once.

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

A clip that is still being read plays by itself once it is there: the Console says once which file is being read. One file takes memory once, however many objects have it. The number of clips is not limited; all together they take up to 1 GiB.

A build does not see a path put together from parts: name the folder `Weapons` in the build settings. See [[Building a Game|Building-a-Game]].
