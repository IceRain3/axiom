[[Русский|Интерфейс]] · **English**

The interface lives inside a **Canvas** object: **Add Object › UI › Canvas**. An Event System comes with it; without one buttons cannot be pressed. Elements are objects inside the canvas with components of the UI group.

## Text with a score

A script on an object with a **Text** component:

```rust
fn update(ctx) {
    ctx.text = "Coins: " + (ctx.globals.coins ?? 0);
}
```

Or from any other script:

```rust
fn fields() { #{ label: object() } }

fn on_score(ctx, points) {
    ctx.fields.label.text = "Score: " + points;
}
```

## A text in the world

A sign on a door or a name above a character needs no canvas. Add the **Rendering › Text Mesh** component to an object. A script changes it the same way, with `ctx.text`:

```rust
fn update(ctx) {
    ctx.text = "Left: " + (ctx.globals.enemies ?? 0);
}
```

## A button

In the button's **On Click** list press **+ Call**, choose an object and a function of its script. Any function with two parameters will do:

```rust
fn play(ctx, button) {
    ctx.broadcast("on_level_start", 1);
    button.active = false;
}
```

## What the second parameter is

| Element | List of calls | Value |
| --- | --- | --- |
| Button | On Click | the button's id |
| Toggle | On Change | `true` or `false` |
| Slider, scrollbar | On Change | a number |
| Dropdown | On Change | the number of the option, from 0 |
| Input field | On Change, On End Edit | text |

A script on the element itself reads and changes `ctx.value`:

```rust
// A health bar: the script is on the slider
fn update(ctx) {
    let player = ctx.find("Player");
    let health = if player != -1 { player.component("Health") } else { () };
    if health != () { ctx.value = (health.hp ?? 0) / 10.0; }
}
```

## Show and hide

A window is an object with children. `menu.active = false` hides all of it.

## The place on the screen

`ctx.screen` is the size of the screen `[width, height]`, `ctx.rect` the element's place `[x, y, width, height]` in pixels. `ctx.to_screen(point)` tells where a point of the world is on the screen.

## Interface from a file (UI Toolkit)

The second way is a `.uxml` document with `.uss` styles, the **UI Toolkit › UI Document** component. A script on the same object changes elements by name:

```rust
fn on_click(ctx, name) {
    if name == "play" { ctx.ui_show = #{ menu: false }; }
}

fn update(ctx) {
    ctx.ui_text = #{ score: ctx.globals.coins ?? 0 };
    ctx.ui_value = #{ health: 50 };
}
```

All elements and their fields: [[UI Components|Components-UI]], layout: [[Layout Components|Components-Layout]].
