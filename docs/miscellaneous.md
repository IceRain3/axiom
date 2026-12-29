# Miscellaneous components

Unity's **Add Component › Miscellaneous** (here **Разное**). Each component has its own WASM Inspector plugin (see [wasm-plugins.md](wasm-plugins.md)); the data lives in the project and is plain arithmetic at run time (no JSON, no model calls in the frame).

## Constraints

`axiom_game::constraints` (project field `constraints`): **Position**, **Rotation**, **Scale**, **Parent**, **Aim** and **Look At Constraint**. Each has sources (an object and a weight, at most 16), `active`, an overall `weight` (blend from the authored pose), an `offset` and per-axis switches.

- Position: the weighted average of the sources' positions plus the offset.
- Rotation: the weighted blend of the sources' rotations, then the offset (Euler degrees).
- Scale: the weighted average of the sources' scales times the offset.
- Parent: the object moves and turns as a child of each source; each source keeps its own translation and rotation offset.
- Aim: `aim_vector` points at the sources; `up_vector` follows the world up — the scene's Y, towards an object, an object's rotation, a vector, or none.
- Look At: +Z towards the sources, upright or towards an up object, with a roll.

`activate_constraint {id, kind, zero}` is Unity's **Activate** (computes offsets so the object stays where it is) and **Zero** (clears them). Constraints are applied after animation, in depth order, so children follow a constrained parent. They work in Play and in the Scene view; the Transform fields keep showing the authored values. A constraint can't name its own object; deleting a source clears it, copy and paste remaps sources inside the copy.

## Animation

The legacy **Animation** player (`animators.legacy`): clips of an imported model, a default clip, play automatically, speed and a wrap mode (`default`, `once`, `loop`, `ping_pong`, `clamp_forever`). It shares the Animator runtime, so scripts use the same `ctx.play_animation = "Name"`, `ctx.play_animation("Name", seconds)` and `ctx.stop_animation = true`. An object may have both: the Animator has the bones its clip has keys for, the Animation the others, and a script reaches the clips of both by name.

## Rendering helpers

- **Billboard Renderer**: an image turned to the camera (upright or facing), with colour, size, bottom pivot and alpha or additive blending. Unlit.
- **Sprite Shape Renderer**: a 2D shape through points in the object's XY plane (optionally Catmull-Rom smoothed), filled with a colour or a tiled image and edged with a strip. It can show only inside or outside **Sprite Masks**.
- **Sprite Mask**: a rectangle or ellipse in the object's XY plane; at most 8 per frame. Masks don't use a sprite's alpha and affect only Sprite Shape Renderers.
- **Volume**: post-processing overrides (exposure, bloom threshold and strength, saturation, contrast, colour filter, vignette, tone curve `tone_mapping`: `none`, `reinhard` or `aces`), global or inside a box or sphere with a blend distance. Volumes are blended by priority and weight on top of the lighting settings' post-processing, which they switch on.
- **Grid**: cell size, gap, layout (rectangle, hexagon, isometric) and axis order; the Scene view draws the cells around a selected grid. It is a placement aid (Tilemap is a later category).

## Particle forces

**Particle System Force Field** (sphere, hemisphere, cylinder, box; start and end range; direction, gravity with focus, rotation with attraction, drag) and **Wind Zone** (directional or spherical with a radius; main, turbulence, pulse) act on Particle Systems in Play, the preview and the Scene view. They don't act on Visual Effect (GPU) particles; there are no trees.

## Terrain

**Terrain** generates a heightfield mesh from value noise (seed, frequency, octaves), a grayscale heightmap image or flat, with a size, a resolution (9–129 points per side), a colour and a tiled texture. Like Unity's TerrainData, the mesh and its material are written to `Terrains/<name>-<id>/` (a new generation per edit; older ones are removed), and the object's mesh points at it. Terrain needs an object without another mesh. NavMesh baking walks its slopes as a heightfield. There is no sculpting brush and no terrain collision yet (Terrain Collider belongs to Physics).
