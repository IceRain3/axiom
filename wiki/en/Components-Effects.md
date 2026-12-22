<!-- Made from the code by the test wiki_describes_every_component. Do not edit by hand. -->
[[Русский|Компоненты-Эффекты]] · **English**

Components from **Add Component › Effects**. The values in the tables are those a component has when it is added.

## Halo

A soft glow around the object that always faces the camera. Size is its diameter in meters. Brightness above 1 gives bloom when post-processing (HDR) is on.

| Field | What it is | At first |
| --- | --- | --- |
| Color | colour | 1, 0.9, 0.6, 1 |
| Size | number from 0.05 to 10 | 1 |
| Brightness | number from 0 to 8 | 1 |

## Lens Flare

A lens flare where the object is (usually on a light source). It disappears when geometry hides the source. “Like the sun”: the flare comes from infinity along the object's −Z axis, like a directional light. A built-in flare is used (glow, streak, ring, reflections); your own flare assets are not supported yet.

| Field | What it is | At first |
| --- | --- | --- |
| Color | colour | 1, 0.95, 0.85, 1 |
| Brightness | number from 0 to 5 | 1 |
| Like the sun | checkbox | off |

## Line Renderer

A ribbon through points that always faces the camera. The points are in the object's space (they move with it) or, with “In the world”, in the scene's. Width and color are at the start (X) and at the end (Y) of the line. Softness blurs the edges. “Additive” adds light (lasers, magic). Up to 256 points.

| Field | What it is | At first |
| --- | --- | --- |
| Points | shown | 2 |
|   1 | vector of 3 | 0, 0, 0 |
|   2 | vector of 3 | 0, 0, 1 |
| In the world | checkbox | off |
| Closed | checkbox | off |
| Width | vector of 2 | 0.1, 0.1 |
| Color: start | colour | 1, 1, 1, 1 |
| Color: end | colour | 1, 1, 1, 1 |
| Brightness | number from 0 to 8 | 1 |
| Blending | choice: Transparent, Additive | Transparent |
| Softness | checkbox | off |

## Particle System

Burst: how many particles come at once at the start. Size: at the beginning (X) and at the end (Y) of life. Opacity is the fourth number of a color: 0 at the end, and the particle melts away. “Soft edge”: a round point instead of a square. Blending “Light” adds the color to what is behind: fire, sparks, magic. “In world”: particles do not follow the object. Particles fly along the object's +Y axis. In the scene they show while the object is selected (as in Unity), in the game always. In a script: ctx.emit_particles = 30; ctx.play_particles = true; ctx.stop_particles = true.

| Field | What it is | At first |
| --- | --- | --- |
| Preset | choice: — preset —, Fire, Sparks, Smoke, Magic, Snow, Explosion | — preset — |
| Shape | choice: Square facing the camera, Cube, Sphere | Square facing the camera |
| Loop | checkbox | on |
| Image | choice from a list | — none — |
| Soft edge | checkbox | on |
| Blending | choice: Transparency, Light | Transparency |
| Particles per second | number from 0 to 300 | 20 |
| Burst | number | 0 |
| Lifetime, s | number from 0.1 to 10 | 2 |
| Speed | number from 0 to 20 | 2 |
| Spread, ° | number from 0 to 180 | 25 |
| Gravity | number from -2 to 2 | 0 |
| Size | vector of 2 | 0.2, 0.05 |
| Color: start | colour | 1, 0.85, 0.4, 1 |
| Color: end | colour | 1, 0.3, 0.1, 0 |
| Brightness | number from 0 to 8 | 1 |
| Max. particles | number | 300 |
| On start | checkbox | on |
| In the world | checkbox | on |

## Projector

Projects a spot, a square or an image onto surfaces inside its pyramid along the object's −Z axis (like a camera). “Darken”: blob shadows under characters, “Light”: pools of light, “Decal”: a picture over the surface. The color's alpha is the strength. Choosing an image (a PNG/JPEG of the project) turns on the shape “Image”; its transparency is the mask. The pyramid is seen while the object is selected.

| Field | What it is | At first |
| --- | --- | --- |
| Projection | choice: Perspective, Orthographic | Perspective |
| Angle, ° | number from 1 to 179 | 30 |
| Aspect | number | 1 |
| Near, m | number | 0.1 |
| Far, m | number | 10 |
| Mode | choice: Darken, Light, Decal | Darken |
| Shape | choice: Circle, Square, Image | Circle |
| Color | colour | 0, 0, 0, 0.6 |
| Drag | number from 0 to 1 | 0.3 |
| Image | choice from a list | — image — |

## Trail Renderer

A trail behind a moving object: each point lives for “Time” seconds. A new point appears when the object has moved by “Min. step”. Width and color: the start (X) is at the object, the end (Y) is the tail. The scene draws the trail of the selected object while you move it (as in Unity), the game always.

| Field | What it is | At first |
| --- | --- | --- |
| Time, s | number from 0.05 to 10 | 1 |
| Min. step, m | number | 0.1 |
| Width | vector of 2 | 0.3, 0 |
| Color: start | colour | 1, 1, 1, 1 |
| Color: end | colour | 1, 1, 1, 0 |
| Brightness | number from 0 to 8 | 1 |
| Blending | choice: Transparent, Additive | Transparent |
| Softness | checkbox | on |
| Emit | checkbox | on |

## Visual Effect

The particles are computed on the graphics card (up to 131,072 per effect, up to 16 effects per scene). The blocks are like in VFX Graph: spawn (capacity, rate, burst), start (shape, lifetime and speed: min X, max Y), update (gravity, drag, noise, a vortex around the object's Y axis), output (color and size at the start X and at the end Y of life, brightness). There is no node graph yet. In the scene it always plays, in the game with the game's time.

| Field | What it is | At first |
| --- | --- | --- |
| Preset | choice: — preset —, Fireflies, Galaxy, Fountain, Snowfall, Magic orb, Sparks | — preset — |
| Capacity | number | 20000 |
| Loop | checkbox | on |
| Particles per second | number | 2000 |
| Burst | number | 0 |
| On start | checkbox | on |
| Shape | choice: Point, Sphere, Cone, Box | Sphere |
| Radius, m | number | 0.5 |
| Lifetime, s | vector of 2 | 1, 2 |
| Speed | vector of 2 | 0.2, 0.8 |
| Gravity | vector of 3 | 0, 0, 0 |
| Drag | number from 0 to 10 | 1 |
| Noise | number from 0 to 20 | 0.5 |
| Frequency | number from 0 to 10 | 1 |
| Vortex | number from -10 to 10 | 0 |
| Color: start | colour | 0.4, 0.7, 1, 1 |
| Color: end | colour | 0.8, 0.3, 1, 0 |
| Brightness | number from 0 to 20 | 2 |
| Size | vector of 2 | 0.06, 0 |
| In the world | checkbox | on |
| Blending | choice: Transparent, Additive | Additive |
