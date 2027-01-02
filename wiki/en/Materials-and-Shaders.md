**English** · [[Русский|Материалы-и-шейдеры]]

A material is an `.amat` file: colour, pictures, shine. An object gets it in the Inspector or from a script: `ctx.material = "Materials/Glass.amat"`.

## Exact Colours

With post-processing, colours go through a tone curve: it presses down what is bright, so a white **Unlit** material or a white sprite comes out grey on the screen, 188 of 255. It was always so, and old scenes look the same. As in Unity, the curve acts on everything in the world, and not on the interface.

For colours exactly as they are set, add a **Volume** component to any object and choose **Tone Curve → None (exact colours)**. Turn off its saturation and vignette, which are on at first. Light brighter than the screen is then cut off at white.

| Curve | White on the screen | How it looks |
| --- | --- | --- |
| None | 255 | colours as they are set |
| Reinhard | 188 | soft, the usual one |
| ACES | 231 | more contrast, like film |

**Contrast** in the same place moves light and dark apart around a middle grey. It is gentle: dark gets darker without falling to black, bright does not run into white, and the hue stays.

## Transparency

Choose **Surface › Transparent** in the material and set its **Opacity**. Transparent places of the picture (the alpha of a `.png`) let things through too. That is how glass, water, smoke and ghosts are made.

For leaves, grass and fences **Surface › Cutout** is better: where the alpha of the picture is below the **Alpha Cutoff** there is a hole, all else is opaque. Such a surface throws a shadow with holes and never gets into the wrong order. Set **Sides › Both** to see a leaf from behind as well.

glTF models bring all of this along: holes, transparency and both sides.

- Transparent surfaces are drawn after the opaque ones, far ones before near ones. The order goes by the middle of an object, and in a mesh of several parts by the middle of each part: a big water with things floating in it is better made of several pieces.
- A transparent material throws no shadow.
- To see the back of a thing through its front, choose **Sides › Both**.
- Particles, sprites and texts in the world are drawn over transparent meshes, even when they are behind them.

## Fading an object

`alpha` works with any material, it does not have to be transparent for that:

```rust
// A ghost comes and goes
fn update(ctx) {
    ctx.alpha = 0.5 + 0.5 * sin(ctx.time);
}
```

When `alpha` is under a half, the shadow of the object disappears.

## A shader of your own

Choose the `custom` shader and a `.wgsl` file in the material. The file has one function that must be there: it gives the colour of a point, and the fourth number tells how opaque the point is. That counts when the surface is transparent.

```wgsl
// Water: waves run with time
fn custom_shade(in: VertexOut, hdr: bool) -> vec4<f32> {
    let strength = in.values.x;
    let wave = sin(in.world.x * 3.0 + game_time() * 2.0) * strength;
    let lit = shade(in, hdr);
    let deep = material.values.x;
    return vec4<f32>(lit.rgb + vec3<f32>(wave * 0.1), clamp(deep + wave * 0.2, 0.0, 1.0));
}
```

| What a shader has | |
| --- | --- |
| `in.world`, `in.normal`, `in.uv`, `in.color.rgb` | the place of the point in the world, its normal, its place on the picture, the colour |
| `shade(in, hdr)` | the usual colour of the material with light and shadows |
| `game_time()` | the seconds of the game, as `ctx.time`: they stand still in a pause; in the editor before Play it is 0 |
| `in.values` | four numbers of the object from a script |
| `material.values` | four numbers of the material, the fields **Number 1…4** |
| `game_value(0)` … `game_value(15)` | numbers of the game, the same for all shaders |
| `game_vector(0)` … `game_vector(3)` | the same numbers by four: handy for a colour |
| `surface_alpha(in)` | the opacity from the picture and the colour of the material |
| `in_fog(in.world, colour)` | the colour in the fog of the scene up to this place; `shade` has it already |
| `picture(base_color, in.uv)` | the picture of the material, sharp at flat angles too, as `ctx.texture_quality` says |
| `camera.eye.xyz` | where the camera is |

A script gives the numbers of an object, each object has its own:

```rust
fn update(ctx) {
    let player = ctx.find("Player");
    if player == -1 { return; }
    let far = distance(ctx.position, player.position);
    ctx.shader_values = [clamp(1.0 - far / 10.0, 0.0, 1.0), ctx.time];
}
```

The editor tells of a mistake in a shader when the material is assigned; the file takes up to 64 KiB. When only the graphics card itself cannot compile a shader, the object is drawn with the plain material, and the Console names the file of the shader.

`discard` takes a point away: it is not seen, and what is behind it is. Write it as often as you like and anywhere, in functions of your own too; the function ends there.

## Numbers of the game

Rain, fog, wind or the time of day concern all shaders. Set them once: any script writes to `ctx.game_values`, and any shader of your own reads it. There are 16 numbers, and nothing cuts them off, so a brightness may as well be 50.

```rust
fn update(ctx) {
    ctx.game_values[0] = 0.5 + 0.5 * sin(ctx.time);   // rain
    ctx.game_values[4] = 3.0;                         // colour of the fog: numbers 4, 5, 6
    ctx.game_values[5] = 3.5;
    ctx.game_values[6] = 5.0;
}
```

```wgsl
fn custom_shade(in: VertexOut, hdr: bool) -> vec4<f32> {
    let lit = shade(in, hdr);
    let rain = game_value(0);
    let fog = game_vector(1).rgb;
    let far = 1.0 - exp(-length(camera.eye.xyz - in.world) * 0.05);
    return vec4<f32>(mix(lit.rgb * (1.0 - rain * 0.4), fog, far), lit.a);
}
```

Different scripts may write different numbers without getting in each other's way. With a new scene and after a restart they are 0 again. In the editor before Play they are 0 too: mind that in the shader.

## Ahead of time

A shader is compiled in the background: the game does not stop, and until it is ready the object looks as it did. To have the new look at once, prepare the material before, for example while a level is loaded:

```rust
fn update(ctx) {
    // true when the material is loaded and its shader is compiled.
    if ctx.prepare_material("Materials/Ice.amat") && ctx.key_down("F") {
        ctx.material = "Materials/Ice.amat";
    }
}
```

A shader that several materials share is compiled once. Materials that are in the scene from the start need no preparing: the game begins when their shaders are ready.

## Tiling and further pictures

- **Tiling**: how often the pictures of the material are laid on the surface: set 20 and 20 for a floor of 40×40. **Offset** moves them, `0.5` by half. Both work on all pictures of the material.
- **Metallic map** and **Roughness map** are multiplied with their sliders. The red is taken. When both are one file, the metal comes from the blue and the roughness from the green, as in glTF.
- **Matte** takes the shine off even where the map says otherwise: 0 is what the map and the slider say, 1 a surface without any shine. The pattern of the map stays until 1.
- **Emission map** is multiplied with “Emission”. Choosing one turns a white emission on by itself when there was none.
- **Occlusion map** keeps the light from all around out of cracks. It does nothing to the sun and to lamps.

The import of glTF and FBX takes these maps by itself. Import models again that were imported before: right-click the file, **Import again**.

## Sky and reflections

The Lighting window, **Sky and reflections**: the light from all around, and what is seen in metal and other shiny things.

- **The scene's sky**: the sky of the main camera (the Skybox component, a gradient or a panorama) or its background colour. When a script changes `ctx.background` the reflections follow within a few frames.
- **Studio**: a room with three lamps, for showing things.
- **Reflections**: objects, the floor and lamps in shiny surfaces: sky only, low, usual, high. They are looked for once for each place that is seen and appear with the next picture; transparent surfaces reflect only the sky. `ctx.reflections` lets the player choose.
- **Reflection occlusion**: the reflection of the sky is weaker where the floor, a wall, another thing or the thing itself stands in its way, so that black gloss has no bright lines below and in its gaps. Instead of the sky the real colour of the thing is seen there, from the last picture, the more blurred the rougher the surface and the farther the thing. The engine knows only what was on the screen; past its edge it takes the floor and the walls to go on. 0 turns it off, which is a little faster.

It is on in new scenes, with the scene's sky. Scenes saved before stay as they were: off, or the studio. The objects of the scene are seen in reflections as long as they are on the screen themselves. The sun and the lamps make highlights but are not drawn in reflections.

## Fog

The **Lighting** window, the section **Fog**. Far things go over into its colour. It is off by default.

- **Exponential**: the same density everywhere. At a density of 0.01, 37 % of a thing's own colour is left at 100 m.
- **Exponential squared**: clear nearby, then thick at once.
- **Linear**: begins and is whole at distances you set.

It works on meshes and particles, and on the material “Unlit”. A shader of your own that does not call `shade` adds the fog itself: `in_fog(in.world, colour)`. The sky, sprites and lines have none: choose a colour like the horizon. From a script:

```rust
fn update(ctx) {
    ctx.fog = #{ kind: "linear", start: 20.0, end: 120.0, color: color(0.6, 0.7, 0.8) };
    ctx.fog.end = 60.0;          // then change it by parts
}
```

**Old scenes.** There used to be a dark fog over everything that could not be turned off: at 100 m three quarters of a colour were lost. It is gone, and far things get lighter. To have it back: exponential, density 0.014, colour (0.012, 0.018, 0.032).
