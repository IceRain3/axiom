<!-- Made from the code by the test wiki_describes_every_component. Do not edit by hand. -->
[[Русский|Компоненты-Интерфейс]] · **English**

Components from **Add Component › UI**. The values in the tables are those a component has when it is added.

They work only on objects inside a canvas: **Add Object › UI › Canvas**.

## Button

A button: a click (press and release over it) calls the script functions of “On Click”: fn name(ctx, id), where id is this button. Object: whose script it is (none: this object). Interactable: switch it off and the control does not react and takes the Disabled color. Transition “Color” tints the Graphic (none: this object's own) with the colors of the states × Multiplier. A button usually has an image on it and text inside.

| Field | What it is | At first |
| --- | --- | --- |
| Graphic | choice from a list | — none — |
| Interactable | checkbox | on |
| Transition | choice: None, Color | Color |
| Normal | colour | 1, 1, 1, 1 |
| Highlighted | colour | 0.96, 0.96, 0.96, 1 |
| Pressed | colour | 0.78, 0.78, 0.78, 1 |
| Selected | colour | 0.96, 0.96, 0.96, 1 |
| Disabled | colour | 0.78, 0.78, 0.78, 0.5 |
| Multiplier | number from 1 to 5 | 1 |

## Dropdown

A drop-down list: a click opens the Options over the interface, choosing one closes it. Caption: an object with a Text that shows the chosen option. “On Change” calls fn name(ctx, index) with the option's number from 0. A script on the object reads and changes ctx.value (the number). Interactable: switch it off and the control does not react and takes the Disabled color. Transition “Color” tints the Graphic (none: this object's own) with the colors of the states × Multiplier.

| Field | What it is | At first |
| --- | --- | --- |
| Graphic | choice from a list | — none — |
| Caption | choice from a list | — none — |
| Value | choice: Option A, Option B, Option C | Option A |
|   0 | text | Option A |
|   1 | text | Option B |
|   2 | text | Option C |
| Interactable | checkbox | on |
| Transition | choice: None, Color | Color |
| Normal | colour | 1, 1, 1, 1 |
| Highlighted | colour | 0.96, 0.96, 0.96, 1 |
| Pressed | colour | 0.78, 0.78, 0.78, 1 |
| Selected | colour | 0.96, 0.96, 0.96, 1 |
| Disabled | colour | 0.78, 0.78, 0.78, 0.5 |
| Multiplier | number from 1 to 5 | 1 |

## Image

Draws an image (or just a color without one) in the object's rectangle; the color multiplies the image. Types: “Simple” stretches it (Aspect: fit without distortion); “9 slices”: edges as wide as the Border (in image pixels: L, R, T, B) are not stretched; “Tiled” repeats it, Pixels per unit are the image's pixels per 100 canvas units; “Fill” shows the Amount: horizontally, vertically or around (clockwise from 12). Catches rays: clicks land on the object (the canvas needs a Graphic Raycaster). An object has one graphic: an Image, a Raw Image or a Text.

| Field | What it is | At first |
| --- | --- | --- |
| Image | choice from a list | — none — |
| Color | colour | 1, 1, 1, 1 |
| Catches rays | checkbox | on |
| Type | choice: Simple, 9 slices, Tiled, Fill | Simple |
| Aspect | checkbox | off |

## Input Field

A click starts typing (Backspace erases, Enter finishes unless it is multiline; so does a click elsewhere). Text: an object with a Text that shows what was typed; Hint: another one, seen while the field is empty. Limit: 0 is none. The type limits the characters (Password and PIN are shown as asterisks). “On Typing”: fn name(ctx, text) on every change, “On End Edit” when finished. A script on the object reads and changes ctx.value (the text). Interactable: switch it off and the control does not react and takes the Disabled color. Transition “Color” tints the Graphic (none: this object's own) with the colors of the states × Multiplier.

| Field | What it is | At first |
| --- | --- | --- |
| Graphic | choice from a list | — none — |
| Text | choice from a list | — none — |
| Hint | choice from a list | — none — |
| Value | text |  |
| Limit | number | 0 |
| Type | choice: Normal, Integer, Count, Letters, digits, Password, PIN | Normal |
| Multiline | checkbox | off |
| Interactable | checkbox | on |
| Transition | choice: None, Color | Color |
| Normal | colour | 1, 1, 1, 1 |
| Highlighted | colour | 0.96, 0.96, 0.96, 1 |
| Pressed | colour | 0.78, 0.78, 0.78, 1 |
| Selected | colour | 0.96, 0.96, 0.96, 1 |
| Disabled | colour | 0.78, 0.78, 0.78, 0.5 |
| Multiplier | number from 1 to 5 | 1 |

## Mask

Children are seen only where this object's image is: a round image makes a round window, clear parts hide. Without an image the rectangle clips; clicks always go by the rectangle. Of masks within masks the nearest gives the shape. Show graphic: draw the object's own image too; switch it off to keep only the clipping. Works on screen canvases.

| Field | What it is | At first |
| --- | --- | --- |
| Show graphic | checkbox | on |

## Outline

An outline: four copies of the object's graphic (image or text) in the Color, moved by ±Offset (canvas units, y goes up), drawn under it. Graphic alpha: follow the graphic's transparency.

| Field | What it is | At first |
| --- | --- | --- |
| Color | colour | 0, 0, 0, 0.5 |
| Offset | vector of 2 | 1, -1 |
| Graphic alpha | checkbox | on |

## Position As UV1

In Unity it copies vertex positions into the second UV channel for your own UI shaders. Here the interface is drawn by built-in shaders without UV1, so the component is kept (for compatibility and scripts) but does not change the picture.

It has no settings.

## Raw Image

Draws a whole texture in the object's rectangle, without slicing. UV: which part of the texture is seen (X, Y from the lower left corner, W, H as shares; W 2 repeats twice, a negative one mirrors). The color multiplies the texture. Catches rays: clicks land on the object.

| Field | What it is | At first |
| --- | --- | --- |
| Texture | choice from a list | — none — |
| Color | colour | 1, 1, 1, 1 |
| Catches rays | checkbox | on |
| UV | vector of 4 | 0, 0, 1, 1 |

## Rect Mask 2D

Clips children to the object's rectangle without a graphic (faster than Mask). Padding (left, bottom, right, top, in canvas units) narrows the window; negative values widen it. Softness is kept, but the edges are hard for now. Works on screen canvases.

| Field | What it is | At first |
| --- | --- | --- |
| Padding | vector of 4 | 0, 0, 0, 0 |
| Softness | vector of 2 | 0, 0 |

## Scroll Rect

Scrolling: the Content (a child object, usually larger than the Viewport) is moved by dragging and the mouse wheel inside the Viewport (none: this object; add a Mask or a Rect Mask 2D to it so that the rest is not seen). “Elastic” comes back from past the edge (Elasticity is the time), “Limited” does not leave the edges. Inertia: keeps moving after release. The bars are objects with a Scrollbar. “On Change” calls fn name(ctx, value), where value is the vertical position (0…1).

| Field | What it is | At first |
| --- | --- | --- |
| Content | choice from a list | — none — |
| Viewport | choice from a list | — none — |
| Horizontal bar | choice from a list | — none — |
| Vertical bar | choice from a list | — none — |
| Horizontal | checkbox | on |
| Vertical | checkbox | on |
| Motion | choice: Free, Elastic, Limited | Elastic |
| Bounciness | number | 0.1 |
| Inertia | checkbox | on |
| Drag | number from 0 to 1 | 0.135 |
| Wheel | number | 1 |

## Scrollbar

A scrollbar: the Handle (an object) takes the share Size of the bar and stands at Value (0…1); dragging and clicking the bar move it. Steps: 0 is smooth, 2…11 only that many positions. A Scroll Rect links the bar with the content. “On Change” calls fn name(ctx, value); a script on the object reads and changes ctx.value. Interactable: switch it off and the control does not react and takes the Disabled color. Transition “Color” tints the Graphic (none: this object's own) with the colors of the states × Multiplier.

| Field | What it is | At first |
| --- | --- | --- |
| Graphic | choice from a list | — none — |
| Handle | choice from a list | — none — |
| Direction | choice: Left to right, Right to left, Bottom to top, Top to bottom | Left to right |
| Value | number from 0 to 1 | 0 |
| Size | number from 0 to 1 | 0.2 |
| Steps | number | 0 |
| Interactable | checkbox | on |
| Transition | choice: None, Color | Color |
| Normal | colour | 1, 1, 1, 1 |
| Highlighted | colour | 0.96, 0.96, 0.96, 1 |
| Pressed | colour | 0.78, 0.78, 0.78, 1 |
| Selected | colour | 0.96, 0.96, 0.96, 1 |
| Disabled | colour | 0.78, 0.78, 0.78, 0.5 |
| Multiplier | number from 1 to 5 | 1 |

## Selectable

The base of controls: it is highlighted, pressed and selected (Event System) without an action of its own. Interactable: switch it off and the control does not react and takes the Disabled color. Transition “Color” tints the Graphic (none: this object's own) with the colors of the states × Multiplier.

| Field | What it is | At first |
| --- | --- | --- |
| Graphic | choice from a list | — none — |
| Interactable | checkbox | on |
| Transition | choice: None, Color | Color |
| Normal | colour | 1, 1, 1, 1 |
| Highlighted | colour | 0.96, 0.96, 0.96, 1 |
| Pressed | colour | 0.78, 0.78, 0.78, 1 |
| Selected | colour | 0.96, 0.96, 0.96, 1 |
| Disabled | colour | 0.78, 0.78, 0.78, 0.5 |
| Multiplier | number from 1 to 5 | 1 |

## Shadow

A shadow: a copy of the object's graphic (image or text) in the Color, moved by Offset (canvas units: x right, y up; 1, −1 is right and down), drawn under it. Graphic alpha: follow the graphic's transparency.

| Field | What it is | At first |
| --- | --- | --- |
| Color | colour | 0, 0, 0, 0.5 |
| Offset | vector of 2 | 1, -1 |
| Graphic alpha | checkbox | on |

## Slider

A slider: pressing and dragging set the Value between Min. and Max. Fill: an object stretched from the start to the value; Handle: an object at the value (their anchors are set automatically). Whole numbers: round it. “On Change” calls fn name(ctx, value). A script on the object reads and changes ctx.value. Interactable: switch it off and the control does not react and takes the Disabled color. Transition “Color” tints the Graphic (none: this object's own) with the colors of the states × Multiplier.

| Field | What it is | At first |
| --- | --- | --- |
| Graphic | choice from a list | — none — |
| Fill | choice from a list | — none — |
| Handle | choice from a list | — none — |
| Direction | choice: Left to right, Right to left, Bottom to top, Top to bottom | Left to right |
| Min. | number | 0 |
| Max. | number | 1 |
| Whole numbers | checkbox | off |
| Value | number | 0 |
| Interactable | checkbox | on |
| Transition | choice: None, Color | Color |
| Normal | colour | 1, 1, 1, 1 |
| Highlighted | colour | 0.96, 0.96, 0.96, 1 |
| Pressed | colour | 0.78, 0.78, 0.78, 1 |
| Selected | colour | 0.96, 0.96, 0.96, 1 |
| Disabled | colour | 0.78, 0.78, 0.78, 0.5 |
| Multiplier | number from 1 to 5 | 1 |

## Text

Text in the object's rectangle (the font is the built-in one or a .ttf or .otf file of the project; the size is in canvas units). Width: “Wrap” by words or “Overflow” past the edge; height: “Truncate” lines that do not fit or “Overflow”. Fit: the largest size from Min. to Max. at which the text fits. A script on this object reads and changes ctx.text, ctx.color, ctx.font_size and ctx.font (an input field and a drop-down write into their text themselves).

| Field | What it is | At first |
| --- | --- | --- |
| Text | text | New Text |
| Font | choice from a list | — built-in — |
| Size | number | 14 |
| Color | colour | 0.2, 0.2, 0.2, 1 |
| Alignment | choice: Upper left, Upper center, Upper right, Left, Center, Right, Lower left, Lower center, Lower right | Upper left |
| Spacing | number | 1 |
| Width | choice: Wrap, Overflow | Wrap |
| Height | choice: Truncate, Overflow | Truncate |
| Fit | checkbox | off |
| Catches rays | checkbox | on |
| Rich text | checkbox | on |

## Toggle

A checkbox: a click turns it on and off. Checkmark: an object seen only while it is on. Group: an object with a Toggle Group, where one checkbox is on at a time. “On Change” calls fn name(ctx, on) with true or false; a script on the object reads and changes ctx.value. Interactable: switch it off and the control does not react and takes the Disabled color. Transition “Color” tints the Graphic (none: this object's own) with the colors of the states × Multiplier.

| Field | What it is | At first |
| --- | --- | --- |
| Graphic | choice from a list | — none — |
| Checkmark | choice from a list | — none — |
| Group | choice from a list | — none — |
| Enabled | checkbox | on |
| Interactable | checkbox | on |
| Transition | choice: None, Color | Color |
| Normal | colour | 1, 1, 1, 1 |
| Highlighted | colour | 0.96, 0.96, 0.96, 1 |
| Pressed | colour | 0.78, 0.78, 0.78, 1 |
| Selected | colour | 0.96, 0.96, 0.96, 1 |
| Disabled | colour | 0.78, 0.78, 0.78, 0.5 |
| Multiplier | number from 1 to 5 | 1 |

## Toggle Group

Checkboxes whose Group is this object work as a switch: turning one on turns the others off. Allow all off: clicking the one that is on turns it off (all may be off).

| Field | What it is | At first |
| --- | --- | --- |
| Allow all off | checkbox | off |
