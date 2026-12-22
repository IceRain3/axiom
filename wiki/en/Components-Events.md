<!-- Made from the code by the test wiki_describes_every_component. Do not edit by hand. -->
[[Русский|Компоненты-События]] · **English**

Components from **Add Component › Events**. The values in the tables are those a component has when it is added.

## Event System

No Standalone Input Module: events are not handled. Add it: Add Component › Events.

One per scene. Together with a Standalone Input Module it turns the mouse and keys into events of objects: hover, press, click, drag, scroll, selection and navigation. The object under the pointer is found by a Physics Raycaster (by colliders, put it on the camera) and a Graphic Raycaster (by visible objects of its hierarchy). In a script: fn on_pointer_click(ctx, event) { … ctx }, and ctx.hovered, ctx.selected and ctx.select = id. Threshold: how many pixels the mouse moves before a drag starts.

| Field | What it is | At first |
| --- | --- | --- |
| Selected first | choice from a list | — none — |
| Navigation | checkbox | on |
| Threshold, px | number | 10 |

## Event Trigger

The object's events and what they do. “Script function” calls fn name(ctx, event) of the target object's script (the list shows functions with two parameters). Other actions: sound, particles, animation, destroy, select. Without an Event System and a Standalone Input Module no events come. The object under the pointer is found by a Physics Raycaster (by its collider) or a Graphic Raycaster (by its visible mesh).

It has no settings.

## Graphic Raycaster

Finds the visible objects (their meshes) of this object and its children under the pointer, through the camera that shows the game. No colliders are needed. On a canvas it finds interface elements. “Front faces”: only objects whose +Z axis points away from the camera (like the front side of UI in Unity). “Blocked by: Colliders”: a collider closer than the object hides it.

| Field | What it is | At first |
| --- | --- | --- |
| Front faces | checkbox | off |
| Blocked by | choice: None, Colliders | None |

## Physics Raycaster

Goes on an object with a camera. A ray from the camera through the pointer finds the nearest collider, and its object gets the events. “Layer mask”: the layers of the colliders that catch events (as Layer and Mask of a collider).

*Goes on an object with a camera.*

| Field | What it is | At first |
| --- | --- | --- |
| Layer mask | number | 4294967295 |
| Range, m | number | 1000 |

## Standalone Input Module

Input for the Event System: the mouse (hover, buttons, wheel) and navigation. The axes and buttons are actions from “File › Input Settings”. Horizontal: plus is right; vertical: minus is up (like W in move_z). Holding a direction: the first step at once, the next after the Delay, then “Repeats per second”. Submit and Cancel send submit and cancel to the selected object. Adds an Event System to this object if the scene has none.

| Field | What it is | At first |
| --- | --- | --- |
| Horizontal | choice: — none —, move_x, move_z, jump, fire | move_x |
| Vertical | choice: — none —, move_x, move_z, jump, fire | move_z |
| Submit | choice: — none —, move_x, move_z, jump, fire | jump |
| Cancel | choice: — none —, move_x, move_z, jump, fire | — none — |
| Repeats per second | number | 10 |
| Delay, s | number | 0.5 |
