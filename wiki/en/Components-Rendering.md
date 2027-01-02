<!-- Made from the code by the test wiki_describes_every_component. Do not edit by hand. -->
[[Русский|Компоненты-Рендеринг]] · **English**

Components from **Add Component › Rendering**. The values in the tables are those a component has when it is added.

## Camera

“Sky” is the Skybox of this object or the default sky; “Color” is a plain background. The Scene and Game windows show the background of the main camera. In Front FOV is for the objects with In Front on.

| Field | What it is | At first |
| --- | --- | --- |
| Background | choice: Sky, Color | Sky |
| Background color | colour | 0.19, 0.3, 0.47, 1 |
| Projection | choice: Perspective, Orthographic | Perspective |
| Field of view | number from 10 to 170 | 50 |
| Near plane, m | number | 0.1 |
| Far plane, m | number | 2000 |
| In Front FOV | number from 10 to 170 | 50 |
| Main | checkbox | on |

## Canvas Renderer

Draws an interface element on a canvas (an image, text and so on). “Hide transparent”: do not draw an element whose color is fully transparent.

| Field | What it is | At first |
| --- | --- | --- |
| Hide transparent | checkbox | off |

## Flare Layer

Works on an object with a Camera

A camera with this component shows lens flares. While no camera has it, flares are seen everywhere (as in old scenes); the Scene window always shows them.

It has no settings.

## LOD Group

Levels of detail: while the group's height on screen (a share of the frame's height; Size is its size in the world) is not less than a level's threshold, that level's objects are seen and those of the other levels are hidden; below the last threshold everything is hidden. The objects are the object itself and its descendants.

| Field | What it is | At first |
| --- | --- | --- |
| LOD 0: % | number | 60 |
| Add | choice from a list | — none — |
| LOD 1: % | number | 30 |
| Add | choice from a list | — none — |
| LOD 2: % | number | 10 |
| Add | choice from a list | — none — |
| Below | shown | 10.0 %: hidden |
| Size | number | 1 |

## Lens Flare

A lens flare where the object is (usually on a light source). It disappears when geometry hides the source. “Like the sun”: the flare comes from infinity along the object's −Z axis, like a directional light. A built-in flare is used (glow, streak, ring, reflections); your own flare assets are not supported yet.

| Field | What it is | At first |
| --- | --- | --- |
| Color | colour | 1, 0.95, 0.85, 1 |
| Brightness | number from 0 to 5 | 1 |
| Like the sun | checkbox | off |

## Light

Shines in every direction; the yellow circles in the scene are its range. Its shadows are drawn to six sides, which costs: turn them on for a few lamps.

| Field | What it is | At first |
| --- | --- | --- |
| Type | choice: Directional, Point, Spot | Point |
| Color | colour | 1, 0.92, 0.8, 1 |
| Intensity | number from 0 to 64 | 8 |
| Range | number from 0.5 to 100 | 10 |
| Shadows | checkbox | off |

## Light Anchor

Usually goes on a light source

Puts the object on an orbit around the target (or the origin) and turns it to face it: Orbit is the angle around the vertical, Height is above the horizon, Roll turns around the ray. It moves the object itself (undone together with the change).

| Field | What it is | At first |
| --- | --- | --- |
| Target | choice from a list | — none — |
| Orbit | number | 0 |
| Height | number | 30 |
| Roll | number | 0 |
| Distance | number | 5 |

## Light Probe Group

Points (in the object's space) where baked light would be measured for moving objects. Seen in the Scene window for the selected object. The engine does not bake light yet: the probes are kept and edited but do not change the picture.

| Field | What it is | At first |
| --- | --- | --- |
| Probes | shown | 8 |
| 1 | vector of 3 | -0.5, -0.5, -0.5 |
| 2 | vector of 3 | 0.5, -0.5, -0.5 |
| 3 | vector of 3 | -0.5, 0.5, -0.5 |
| 4 | vector of 3 | 0.5, 0.5, -0.5 |
| 5 | vector of 3 | -0.5, -0.5, 0.5 |
| 6 | vector of 3 | 0.5, -0.5, 0.5 |
| 7 | vector of 3 | -0.5, 0.5, 0.5 |
| 8 | vector of 3 | 0.5, 0.5, 0.5 |

## Light Probe Proxy Volume

A grid of in-between probes around a large object, so that baked light changes along it. Its own box is seen in the Scene window. Like a Light Probe Group it is kept for baked light, which the engine does not have yet.

| Field | What it is | At first |
| --- | --- | --- |
| Grid | vector of 3 | 4, 4, 4 |
| Bounds | choice: Auto (object), Auto (world), Own | Auto (object) |
| Refresh | choice: Auto, Every frame, From a script | Auto |
| Quality | choice: Normal, Low | Normal |

## Occlusion Area

A box of an area for hiding what is not seen (occlusion culling); shown in the Scene window. “For the camera”: the camera may be inside. Nothing has to be set up: what is outside the camera's view or behind a wall the engine leaves out by itself. The box does not change that, its data is only kept.

| Field | What it is | At first |
| --- | --- | --- |
| Size | vector of 3 | 1, 1, 1 |
| Center | vector of 3 | 0, 0, 0 |
| For the camera | checkbox | on |

## Occlusion Portal

An opening (a door) for baked occlusion: a closed portal would hide what is behind it. The engine leaves out what is behind walls and closed doors without it too; the portal is only kept and does not change the picture.

| Field | What it is | At first |
| --- | --- | --- |
| Open | checkbox | on |

## Reflection Probe

A volume (its box is seen in the Scene window) inside which shiny surfaces would reflect the probe's surroundings. For now the engine has one common environment (the Lighting window) and does not bake cube maps: the settings are kept, but the probe gives no reflections.

| Field | What it is | At first |
| --- | --- | --- |
| Resolution | choice: 16, 32, 64, 128, 256, 512, 1024, 2048 | 128 |
| Type | choice: Baked, Custom, Real time | Baked |
| Importance | number | 1 |
| Brightness | number | 1 |
| Projection | checkbox | off |
| Blend distance | number | 1 |
| Size | vector of 3 | 10, 10, 10 |
| Offset | vector of 3 | 0, 0, 0 |
| HDR | checkbox | on |
| Shadows up to | number | 100 |
| Near plane | number | 0.3 |
| Far plane | number | 1000 |

## Skybox

Works on an object with a Camera

The sky this camera draws behind the scene (with the camera's Background: Sky): a gradient of zenith, horizon and ground, or a 360°×180° panorama (an equirectangular image). Without this component the camera draws the default sky; the Scene and Game windows show the main camera's sky.

| Field | What it is | At first |
| --- | --- | --- |
| Type | choice: Gradient, Panorama | Gradient |
| Zenith | colour | 0.22, 0.42, 0.78, 1 |
| Horizon | colour | 0.72, 0.8, 0.88, 1 |
| Ground | colour | 0.32, 0.3, 0.28, 1 |
| Tint | colour | 1, 1, 1, 1 |
| Exposure | number | 1 |
| Rotation | number | 0 |

## Sorting Group

Sprites and tilemaps of this object and its descendants are sorted together: first by the group's order (a larger one is on top), then by their own orders. Nested groups are sorted inside the outer one; “From the root”: ignore the outer groups.

| Field | What it is | At first |
| --- | --- | --- |
| Order | number | 0 |
| From the root | checkbox | off |

## Sprite Renderer

An image on a rectangle in the object's XY plane, without lighting. Size 0 × 0 follows the image's pixels (pixels / “Pixels per unit”); “Tiled” repeats the image over the given size. Pivot: the point of the image at the object's origin (0.5, 0.5 is the center). Order and a Sorting Group decide what is on top.

| Field | What it is | At first |
| --- | --- | --- |
| Sprite | choice from a list | — none — |
| Color | colour | 1, 1, 1, 1 |
| Flip: X | checkbox | off |
| Flip: Y | checkbox | off |
| Mode | choice: Normal, Tiled | Normal |
| Size | vector of 2 | 0, 0 |
| Pixels per unit | number | 100 |
| Pivot | vector of 2 | 0.5, 0.5 |
| Order | number | 0 |
| Mask | choice: None, Inside the mask, Outside the mask | None |

## Streaming Controller

Works on an object with a Camera

Hints for streaming textures for this camera: the mip bias and loading in advance. For now the engine loads whole textures when a scene opens, without mips or streaming, so the settings are kept but change nothing.

| Field | What it is | At first |
| --- | --- | --- |
| Mip bias | number | 0 |
| Load in advance | checkbox | off |

## Text Mesh

A text right in the world: signs, names, pointers. It needs no Canvas. It stands in the object's XY plane, without lighting, and reads from the +Z side. Size is the height of a line in meters, Pivot is the point of the text at the object's origin. Lines break only where you press Enter. Order works as with sprites: higher is on top, and where it is equal the nearer one covers the farther. Font is the built-in one or a .ttf or .otf file of the project. A script on this object reads and changes ctx.text.

| Field | What it is | At first |
| --- | --- | --- |
| Text | text | New Text |
| Font | choice from a list | — built-in — |
| Size | number | 0.5 |
| Color | colour | 1, 1, 1, 1 |
| Pivot | choice: Upper left, Upper center, Upper right, Left, Center, Right, Lower left, Lower center, Lower right | Center |
| Spacing | number | 1 |
| Order | number | 0 |

## URP Decal Projector

A decal: an image (or a plain color without one) is projected onto surfaces inside the box. Size is the box's width, height and depth; it reaches along the object's −Z (the way lights and cameras look in this engine; in Unity it is +Z), Pivot moves the box. Farther than Range from the camera it is not drawn.

| Field | What it is | At first |
| --- | --- | --- |
| Image | choice from a list | — none — |
| Color | colour | 1, 1, 1, 1 |
| Size | vector of 3 | 1, 1, 1 |
| Pivot | vector of 3 | 0, 0, 0.5 |
| Loop | vector of 2 | 1, 1 |
| Slide | vector of 2 | 0, 0 |
| Opacity | number from 0 to 1 | 1 |
| Range | number | 1000 |
