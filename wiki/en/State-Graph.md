[[Русский|Граф-состояний]] · **English**

# A graph of states: the animator controller

Without a graph a script switches clips: `ctx.play_animation("Run", 0.2)`. With one the script only says what happens (“speed 2”, “a blow”), and the controller decides which clip plays and how to get to it. The graph is kept in an `.acontroller` file, and many characters may have the same one.

## Making one

1. Select an object with an Animator.
2. Press **New graph** in the Inspector. A file comes into the folder `Animations`, with a state for each clip of the Animator.
3. The **Animator** window opens (it is in the **Window** menu too).

The green state is the start. States are moved with the mouse, a line is drawn from `out` to `in`, `Del` deletes the selected state. Ctrl+Z and Ctrl+Y work as usual. The graph is saved with the scene or by **Save**.

## Parameters

| Kind | What for | In a script |
| --- | --- | --- |
| Number | speed, direction | `ctx.set_animation("speed", 2.5)` |
| Integer | the number of a weapon | `ctx.set_animation("weapon", 1)` |
| Yes/no | in the air, crouching | `ctx.set_animation("grounded", ctx.is_grounded)` |
| Trigger | a blow, a jump: fires and goes back by itself | `ctx.set_animation("attack", true)` |

```rust
fn update(ctx) {
    ctx.set_animation("speed", ctx.velocity.length);
    if ctx.key_down("F") { ctx.set_animation("attack", true); }
}
```

To read one: `ctx.animation_value("speed")`. When there is no such parameter, the **Console** names those like it, once.

## A state

Select a state, and its settings come below the graph.

- **Clip**: one clip, by its name in the list of the Animator. So characters with clips of their own under the same names can share a controller.
- **Mix by a number**: several clips on a line: 0 is `Idle`, 2 is `Walk`, 6 is `Run`. Between the points the clips are mixed.
- **Mix by two numbers**: clips on a plane: forwards, back, left, right. For strafing.
  - **Mix: By direction** (Freeform Directional in Unity) is for steps to all sides. Forwards and right together are a whole step across. New mixes begin so.
  - **By place** (Freeform Cartesian) is for numbers that mean different things, like speed and turn. Mixes made before stay so: switch those for strafing yourself.
- **Speed**: a factor, and a parameter to multiply it with.
- **Loop**: As the clip, Yes or No.

The clips of a mix keep step: a walk and a run of different length fit themselves to each other. Events come from the clip that has the most of the mix.

## A transition

Select a state, and the transitions out of it come below.

- **within, s**: how many seconds it takes.
- **Wait for**: how much of the clip has to play: 1 is its end, 0.5 the middle.
- **if**: the conditions. All of them have to hold. For “or” make a second transition.
- **May be interrupted**: another transition may begin before this one is over.

A transition needs one of them at least: a condition or a wait. The node **Any state** is for blows and death: a transition from it works everywhere and is looked at first.

## Layers

The first layer moves the whole body. **Add layer** gives one more graph on some of the bones, such as `Spine`: the legs run, the arms reload. A state without a clip does nothing and what is below shows, so a new layer begins with one. A script changes the **Weight** too: `ctx.set_animation_layer("Upper", #{ weight: 0.5 })`.

## While the game runs

The window shows the state it is in in orange, and how much of it has played. Parameters can be changed in the window right in the game. Changes of the graph are in it at once.

From a script: `ctx.animation.state` is the name of the state, `ctx.animation_layer("Upper").state` that of a layer. `ctx.play_animation("Hit", 0.1)` goes to the state of that name when the Animator has a controller. Layers a script makes and events of clips work as before.
