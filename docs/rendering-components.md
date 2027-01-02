# Rendering components

Add Component › **Рендеринг** lists Unity's rendering components, one
WASM plugin each. Camera and Light are the engine's camera and light
components (on empty objects only); the others are effect components
(`EffectComponents` in `axiom_game::effects`, edited with `set_effect` /
`add_effect` / `remove_effect`).

| Component | Plugin | What it does here |
| --- | --- | --- |
| Camera | `camera_basic` | Field of view, main camera and **Фон**: *Небо* (the object's Skybox, or the default gradient sky) or *Цвет* (a solid background colour). Cameras saved before keep their dark solid background; new ones draw the sky. |
| Light | `light_basic` | Directional, point or spot light (see [lighting](wasm-plugins.md)). Add Component gives an empty object a point light. |
| Lens Flare | `lens_flare_basic` | The same component as under Эффекты. |
| Flare Layer | `flare_layer` | On a camera: that camera shows Lens Flares. While no camera has one, flares show everywhere (older scenes); the Scene view always shows them. |
| LOD Group | `lod_group` | Levels of renderers (the object and its descendants) chosen by the group's height on screen: its world **Размер** over the view's height at that distance. Objects of the other levels are hidden; below the last level everything is. Works in the player and in both editor views. No cross-fading. |
| Light Anchor | `light_anchor` | Moves its object onto an orbit around a target (or the origin) — yaw, pitch, roll, distance — facing it, in the same undo step as the edit. |
| Light Probe Group | `light_probe_group` | Probe positions, edited one by one or laid out as a grid, drawn in the Scene view. **Stored only**: the engine does not bake lighting. |
| Light Probe Proxy Volume | `light_probe_proxy_volume` | Bounds, grid resolution, refresh and quality; a custom box is drawn. **Stored only.** |
| Occlusion Area | `occlusion_area` | A box (drawn) for occlusion culling. **Stored only**: the renderer leaves out what is behind something by the depth of its last pictures, without baking (`gpu3d/hidden.rs`). |
| Occlusion Portal | `occlusion_portal` | Open / closed. **Stored only.** |
| Reflection Probe | `reflection_probe` | Type, importance, intensity, box projection, blend distance, box (drawn), resolution, HDR, clipping planes, custom image. **Stored only**: shiny surfaces reflect the one global environment (Lighting window: the sky of the scene or the studio); probes are not baked. |
| Skybox | `skybox` | On a camera with **Фон: Небо**: a gradient (zenith, horizon, ground) or an equirectangular panorama image, with tint, exposure and rotation. The sky is drawn where nothing else was (renderer `SkyDraw`), before transparent effects. The Scene and Game views show the main camera's sky. |
| Sorting Group | `sorting_group` | Sprite Renderers and Tilemaps of the object and its children sort by the group's order first (nested groups inside it; **От корня** ignores outer groups). |
| Sprite Renderer | `sprite_renderer` | An unlit image on a quad in the object's XY plane: colour, flip, simple or tiled, size (0 × 0: pixels / pixels per unit), pivot, order in layer, Sprite Mask interaction. |
| Streaming Controller | `streaming_controller` | Mip bias and preload of a camera. **Stored only**: textures load whole, without streaming. |
| URP Decal Projector | `decal_projector` | An image (or plain colour) projected onto surfaces inside a box: colour, size (width, height, depth), pivot, tiling, offset, opacity, draw distance. The box reaches along the object's **−Z** (the engine's convention for lights, cameras and projectors; URP uses +Z). |
| Text Mesh | `text_mesh` | A text in the world on the object's XY plane, unlit, without a Canvas: text, line height in metres, colour, the point of the text at the object, line spacing. Scripts read and change it as `ctx.text`. Drawn over Sprite Renderers behind it; at most 1024 in a scene. |
| Canvas Renderer | `canvas_renderer` | Cull transparent mesh. **Stored only** until Canvas UI is drawn. |

Limits: cameras have no
near/far clip, orthographic projection or viewport rectangle settings yet;
the solid background colour is in linear light before tone mapping, so it
looks darker than picked when post-processing is on.
