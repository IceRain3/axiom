<!-- Made from the code by the test wiki_describes_every_component. Do not edit by hand. -->
[[Русский|Компоненты-Разное]] · **English**

Components from **Add Component › Miscellaneous**. The values in the tables are those a component has when it is added.

## Aim Constraint

No sources: add an object to follow.

Points an axis of the object (Target) at the sources (their weighted middle); the Up axis looks up: along the scene, at an object, like an object, along a vector or “None” (the smallest rotation). “Activate” keeps the offsets so that the object stays where it is; “Zero” removes them and the object goes to the sources. Works in the Scene window and in the game; the object's children follow it.

| Field | What it is | At first |
| --- | --- | --- |
| Enabled | checkbox | on |
| Weight | number from 0 to 1 | 1 |
| Target | vector of 3 | 0, 0, 1 |
| Up | vector of 3 | 0, 1, 0 |
| World up | choice: Scene, At object, Like object, Vector, None | Scene |
| Rotation | vector of 3 | 0, 0, 0 |
| Axes: X | checkbox | on |
| Axes: Y | checkbox | on |
| Axes: Z | checkbox | on |

## Animation

No clips: add a clip of the model (.aanim).

Plays the clips of a model without an Animator (like Animation in Unity). The main clip plays by itself when Play on start is on. At the end: “Once” plays and returns to the start; “Loop”, “Back and forth”, “Hold the end”. In a script: ctx.play_animation = "Name", ctx.stop_animation = true.

| Field | What it is | At first |
| --- | --- | --- |
| Play on start | checkbox | on |
| At the end | choice: Default, Once, Loop, Back and forth, Hold the end | Default |
| Speed | number | 1 |

## Animator

No clips. Add .aanim files from the model's folder (importing glTF creates them).

Clips move child objects by name (Armature/Hips/…). ▶ shows a clip in the Scene window; the game plays the “Start” clip. In a script: ctx.play_animation("Run", 0.2) goes over to a clip in 0.2 s; ctx.stop_animation = true.

| Field | What it is | At first |
| --- | --- | --- |
| Controller | choice from a list | — none — |
| Speed | number from -3 to 3 | 1 |
| Loop | checkbox | on |
| Root motion | checkbox | off |
| On start | checkbox | on |

## Billboard Renderer

An image that always faces the camera (distant trees, signs, sprites in 3D). “Upright” turns around the vertical only; “Facing the camera” turns fully. Bottom at pivot: the object stands on the lower edge of the image. Transparent parts are not seen. No light or shadows.

| Field | What it is | At first |
| --- | --- | --- |
| Image | choice from a list | — none — |
| Color | colour | 1, 1, 1, 1 |
| Size | vector of 2 | 1, 1 |
| Rotation | choice: Upright, Facing the camera | Upright |
| Bottom at pivot | checkbox | on |
| Blending | choice: Transparent, Additive | Transparent |

## Grid

A grid of cells for placing objects (the base of a tilemap): cell size, gap, layout (rectangles, hexagons, isometric) and the order of the axes (XYZ is the XY plane, XZY is on the ground). The Scene window shows the cells around a selected grid. The Tilemap component draws the tiles.

| Field | What it is | At first |
| --- | --- | --- |
| Cell | vector of 3 | 1, 1, 0 |
| Skin | vector of 3 | 0, 0, 0 |
| Layout | choice: Rectangle, Hexagon, Isometric | Rectangle |
| Axes | choice: XYZ, XZY, YXZ, YZX, ZXY, ZYX | XYZ |

## Look At Constraint

No sources: add an object to follow.

Turns the object's front (+Z) to the sources, keeping its top along the scene or toward the Up object; Roll turns around the view. “Activate” keeps the offsets so that the object stays where it is; “Zero” removes them and the object goes to the sources. Works in the Scene window and in the game; the object's children follow it.

| Field | What it is | At first |
| --- | --- | --- |
| Enabled | checkbox | on |
| Weight | number from 0 to 1 | 1 |
| Roll | number | 0 |
| Up to object | checkbox | off |
| Rotation | vector of 3 | 0, 0, 0 |

## Parent Constraint

No sources: add an object to follow.

The object moves and turns like a child of the sources (the hierarchy stays the same): “Activate” remembers its place relative to each source. Position and Rotation: which axes follow. “Activate” keeps the offsets so that the object stays where it is; “Zero” removes them and the object goes to the sources. Works in the Scene window and in the game; the object's children follow it.

| Field | What it is | At first |
| --- | --- | --- |
| Enabled | checkbox | on |
| Weight | number from 0 to 1 | 1 |
| Position: X | checkbox | on |
| Position: Y | checkbox | on |
| Position: Z | checkbox | on |
| Rotation: X | checkbox | on |
| Rotation: Y | checkbox | on |
| Rotation: Z | checkbox | on |

## Particle System Force Field

Acts on particles inside the shape (between Start and End): Direction is a constant acceleration along the object's axes; Attraction pulls to the center (below zero: away from it), Focus moves the attracting point to the edge; Rotation is a vortex around the object's Y axis, Hold is how well particles keep to the circle; Drag takes away speed. A Visual Effect is not affected by the field.

| Field | What it is | At first |
| --- | --- | --- |
| Shape | choice: Sphere, Hemisphere, Cylinder, Box | Sphere |
| Start | number | 0 |
| At the end | number | 5 |
| Direction | vector of 3 | 0, 0, 0 |
| Attraction | number | 2 |
| Focus | number from 0 to 1 | 0 |
| Rotation | number | 0 |
| Hold | number from 0 to 1 | 0.5 |
| Drag | number | 0 |

## Position Constraint

No sources: add an object to follow.

Puts the object at the (weighted) middle of the sources plus Offset, on the marked axes. Weight: how strongly (0 does not move it). “Activate” keeps the offsets so that the object stays where it is; “Zero” removes them and the object goes to the sources. Works in the Scene window and in the game; the object's children follow it.

| Field | What it is | At first |
| --- | --- | --- |
| Enabled | checkbox | on |
| Weight | number from 0 to 1 | 1 |
| Offset | vector of 3 | 0, 0, 0 |
| Axes: X | checkbox | on |
| Axes: Y | checkbox | on |
| Axes: Z | checkbox | on |

## Rotation Constraint

No sources: add an object to follow.

Turns the object like the sources (a weighted mix) plus Rotation, on the marked axes. “Activate” keeps the offsets so that the object stays where it is; “Zero” removes them and the object goes to the sources. Works in the Scene window and in the game; the object's children follow it.

| Field | What it is | At first |
| --- | --- | --- |
| Enabled | checkbox | on |
| Weight | number from 0 to 1 | 1 |
| Rotation | vector of 3 | 0, 0, 0 |
| Axes: X | checkbox | on |
| Axes: Y | checkbox | on |
| Axes: Z | checkbox | on |

## Scale Constraint

No sources: add an object to follow.

The object's scale is the sources' average scale times the Multiplier, on the marked axes. “Activate” keeps the offsets so that the object stays where it is; “Zero” removes them and the object goes to the sources. Works in the Scene window and in the game; the object's children follow it.

| Field | What it is | At first |
| --- | --- | --- |
| Enabled | checkbox | on |
| Weight | number from 0 to 1 | 1 |
| Multiplier | vector of 3 | 1, 1, 1 |
| Axes: X | checkbox | on |
| Axes: Y | checkbox | on |
| Axes: Z | checkbox | on |

## Sprite Mask

A window for a Sprite Shape Renderer with “Mask: inside” (seen only inside the mask) or “outside” (seen outside it). A rectangle or an ellipse in the object's XY plane; the mask itself is not drawn, the Scene window outlines the selected one. Up to 8 masks work in one frame.

| Field | What it is | At first |
| --- | --- | --- |
| Shape | choice: Rectangle, Ellipse | Rectangle |
| Size | vector of 2 | 2, 2 |

## Sprite Shape Renderer

A flat shape through points in the object's XY plane (platforms, hills, islands in 2D). A closed shape is filled with a color or a texture (repeated every “Tile” meters), and an edge of the given width goes along its outline. Smooth: a smooth curve through the points. Mask: show it only inside or outside a sprite mask. No light or shadows.

| Field | What it is | At first |
| --- | --- | --- |
| Points | shown | 4 |
| 1 | vector of 2 | -1, -1 |
| 2 | vector of 2 | 1, -1 |
| 3 | vector of 2 | 1, 1 |
| 4 | vector of 2 | -1, 1 |
| Closed | checkbox | on |
| Smooth | checkbox | off |
| Fill | checkbox | on |
| Fill color | colour | 0.45, 0.7, 0.35, 1 |
| Tile, m | number | 1 |
| Edge | number | 0.15 |
| Edge color | colour | 0.25, 0.18, 0.1, 1 |
| Mask | choice: None, Inside the mask, Outside the mask | None |
| Texture | choice from a list | — none — |

## Terrain

Ground with relief from the object's corner: Size is its width (X), the height of the hills (Y) and its length (Z), Resolution is the points per side. Relief: hills from noise (Seed, Frequency, Detail), from a gray image (black is low, white is high) or flat. The mesh is created in the Terrains/ folder on every change (like TerrainData in Unity) and updated in the Scene window. Navigation agents walk on the slopes. Add a Terrain Collider to stand on the ground and bump into it.

*Goes on an object without a mesh.*

| Field | What it is | At first |
| --- | --- | --- |
| Size | vector of 3 | 50, 6, 50 |
| Resolution | number | 65 |
| Relief | choice: Hills (noise), Height map, Flat | Hills (noise) |
| Seed | number | 1 |
| Frequency | number | 3 |
| Detail | number | 4 |
| Color | colour | 0.42, 0.55, 0.3, 1 |
| Loop | number | 10 |
| Texture | choice from a list | — none — |

## Volume

Changes post-processing: everywhere (Global) or when the camera is inside the shape (smoothly over the Transition meters before it). A checkbox turns a setting on; those that are off stay as in the lighting settings. Several volumes are mixed by Priority (a larger one wins) and Weight. A volume turns HDR post-processing on even if it is off in the lighting. Saturation 0 is gray, 2 is vivid; Filter multiplies the color. The tone curve decides what becomes of light brighter than the screen: Reinhard (the usual one) gently presses everything down, and white comes out grey; ACES has more contrast, like film; without a curve the colours of unlit materials and sprites are seen exactly as they are set, and what is too bright is cut off at white.

| Field | What it is | At first |
| --- | --- | --- |
| Global | checkbox | on |
| Weight | number from 0 to 1 | 1 |
| Priority | number | 0 |
| Exposure | checkbox | off |
| Exposure | number | 0 |
| Bloom threshold | checkbox | off |
| Bloom threshold | number | 0 |
| Bloom strength | checkbox | off |
| Bloom strength | number | 0 |
| Saturation | checkbox | on |
| Saturation | number | 1.2 |
| Contrast | checkbox | off |
| Contrast | number | 0 |
| Vignette | checkbox | on |
| Vignette | number | 0.25 |
| Filter | checkbox | off |
| Tone Curve | choice: As in Lighting, None (exact colours), Reinhard (soft), ACES (like film) | As in Lighting |

## Wind Zone

Wind for particles and cloth. “Directional” blows along the object's +Z everywhere (an arrow in the Scene window), “Spherical” from the object within the Radius, weaker toward its edge. Gusts are random swirls; Pulse with its Frequency makes the wind stronger and weaker.

| Field | What it is | At first |
| --- | --- | --- |
| Mode | choice: Directional, Spherical | Directional |
| Force | number | 1 |
| Gusts | number | 1 |
| Pulse | number | 0.5 |
| Frequency | number | 0.01 |
