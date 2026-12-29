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

## Ready elements

**Add Object** › **UI** makes a whole element: a text, an image, a button with its caption, a toggle, a slider, a scrollbar, a scroll view, a dropdown, an input field and a panel. The parts are linked already, and one undo takes all of it back. The element goes into the selected object on a canvas; when another object is selected, to the first canvas of the scene, and when there is none, a canvas comes with it and an Event System.

- The rows of a **scroll view** go into `Content`. Give it a Vertical Layout Group and a Content Size Fitter, and its height is worked out. The bar and the list move each other, and the length of the handle shows how much of the list is seen.
- Change the looks on the parts: `Background`, `Fill` and `Handle` of a slider, `Background` and `Checkmark` of a toggle.

## A button

In the button's **On Click** list press **+ Call**, choose an object and a function of its script. Any function with two parameters will do:

```rust
fn play(ctx, button) {
    ctx.broadcast("on_level_start", 1);
    button.active = false;
}
```

## As large as the text

Texts and pictures tell how much room they need: a text its width without breaks, and in a given width the height of all its lines; a picture the size of its file (sliced and tiled ones only their edges).

- **A tooltip as large as its text.** A Content Size Fitter on the object with the text, with the preferred size for both width and height.
- **A chat message.** Give the width yourself and fit only the height: the text wraps and the object grows down.
- **A button as wide as its caption.** A Horizontal Layout Group with padding and a Content Size Fitter on the button, the text inside. Switch the sizes of children (width and height) on in the group: without that they stay as large as they are.

A Layout Element on the same object has the last word: its numbers go before the size of the text or the picture. When a script changes `text`, all of it is laid out again.

## Who gets a click

A click goes to the topmost thing drawn under the pointer: an image, a raw image or a text with **Raycast Target** on. The event is for it, or for the nearest parent that handles it, so a label inside a button is not in the way of the button. When nobody handles it the click is gone: neither a button underneath nor an object in the world gets it. That is how an open window covers the buttons under it.

- Switch “Raycast Target” off to let clicks through: for a fade, a crosshair, ornaments, captions over buttons.
- **Blocks Raycasts** of a Canvas Group is for everything inside.
- What a mask cuts off cannot be clicked.
- A button or a script on an object that draws nothing takes clicks with its whole rectangle.

> Images and texts that handle nothing used to let clicks through. Their Raycast Target is on from the start, so in old scenes a button under a clear image or a text may stop working. The Console names such pairs when the game starts: “what is on top” – “the button”. Switch it off on the upper one.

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

## How an element looks

A script changes an element in place at next to no cost, every tick if needed. A restart of the scene brings everything back.

```rust
fn fields() { #{ icon: object(), panel: object() } }

fn show_weapon(ctx, name) {
    let icon = ctx.fields.icon;
    icon.picture = "Images/" + name + ".png";
    icon.color = color(1, 0.9, 0.6);
    icon.ui_size = [64, 64];
}

// A window slides in from below and appears
fn update(ctx) {
    let panel = ctx.fields.panel;
    if panel == -1 || panel.ui_position == () { return; }
    let t = min(1.0, ctx.time * 2.0);
    panel.alpha = t;
    panel.ui_position = [0, -200 * (1.0 - t)];
}
```

`alpha` and `interactable` on an object with a **Canvas Group** act on the whole window. A new picture is read in the background, and the one before it shows until then.

## A font of your own

Put a `.ttf` or `.otf` file into the project and choose it in the **Font** field of a Text or Text Mesh component. From a script: `ctx.font = "Fonts/Title.ttf"`. Letters the file lacks come from the built-in font. A built game takes the file along by itself.

## Size, line breaks and tags

- The **size** is that of the letters, as in Unity: 24 here is 24 there.
- A text goes to the next line at spaces, and a word wider than the line is cut by letters.
- Signs a font lacks (₽, ✓, arrows) come from the fonts of the engine. A letter that none of them has is named once in the Console.
- Letters of a text that is not turned stand on whole pixels, so small ones are sharp. Large letters are sharp up to 512 pixels.

**Rich Text** changes the look of a part of the text:

```
Plain <b>bold</b> <i>italic</i> <color=#ff8000>coloured</color> <size=40>large</size>
```

A colour is `#rrggbb`, `#rrggbbaa` or a name: `red`, `lime`, `blue`, `yellow`, `orange`, `white`, `black`, `grey`. A tag that is not closed is shown as it is. Input fields have no tags.

> The size used to be the height of a line, and letters were 10 to 25 % smaller, depending on the font. Old scenes and prefabs are worked out anew when they are opened: they look the same, but the number in the Inspector is another one, such as 19.9 for 24. In scripts `ctx.font_size = 24` makes larger letters than before: look at such places. Rich Text is off in old scenes.

## Keyboard and gamepad

Select the first button when a menu opens, and the arrows, WASD or the stick take the selection to the nearest button that way:

```rust
fn fields() { #{ first: object() } }

fn on_enable(ctx) {
    ctx.select = ctx.fields.first;
}
```

While nothing is selected the keys belong to the game alone. After that a click on a button takes the selection there, and a click past everything drops it. The space bar or the lower gamepad button presses what is selected. A slider takes the arrows along itself. The actions for this are set in the **Standalone Input Module** component. When a script with `on_move(ctx, event)` is on the selected object, it moves the selection instead.

## A dropdown

An open list has the room to the edge of the screen, downwards or upwards. When the options do not fit, scroll with the wheel, the bar on the right or the arrows; it opens at the chosen one. It looks like its element: font, size and colour of the letters are those of the caption, the background is the colour of the image. A half clear background becomes solid in the list, so that the letters can be read.

## An input field

The arrows, Home, End, Delete, selecting with Shift and the mouse, Ctrl+A, C, X and V, undo and redo (Ctrl+Z, Ctrl+Y), and whole words with Ctrl all work. A password is not copied. A click puts the caret, Enter ends typing, and in a field of several lines starts a new one.

A script can start typing without a click. Escape reaches scripts while a field is typed into:

```rust
fn fields() { #{ chat: object() } }

fn update(ctx) {
    let chat = ctx.fields.chat;
    if chat == -1 || chat.typing == () { return; }
    if ctx.key_down("T") { chat.value = ""; chat.typing = true; }
    if ctx.key_down("Escape") { chat.typing = false; }
}
```

`typing = false` only closes the field, the functions of “On end edit” are not called. Without an input field `ctx.typed` gives the letters typed: for a console of your own, for one.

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
