# Rendering foundation (v0.5)

Axiom uses wgpu 24 for GPU access and winit 0.30 for desktop windows. The scene extraction, instance layout, camera, shaders and draw submission belong to Axiom. This is a deliberately small 2D backend, not a general render graph or a finished 3D engine.

## Run without a model

Requires a desktop graphics adapter and working graphics drivers. The example creates 2,500 moving entities, wraps them around a fixed region and draws them as colored discs. FPS in the title is measured presentation throughput, affected by vsync, GPU, drivers and window size. It is not a general engine benchmark.

Controls: Space pause/resume, arrow keys pan, plus/minus zoom, Home reset, Esc exit.

## Architecture

- RenderPlugin: typed RenderSettings service and reflected commands.
- Frame: reusable CPU instance vector; orthographic projection and simple viewport culling.
- Renderer: surface/device/queue, one persistent instance buffer, one render pipeline and one instanced draw for nonempty frames.
- WGSL: procedural quad and soft-edged disc shader.
- Sandbox: winit event loop, fixed 60 Hz simulation, bounded catch-up and window lifecycle. Demo-specific wrapping lives here rather than in the core.

The GPU feature is disabled by default; the core and runtime never depend on the renderer. The CLI's optional render feature adds render metadata and CPU extraction commands without opening a window. The GPU viewer is a separate process and is not connected to CLI sessions yet.

```sh
cargo run -p axiom-cli --features render -- serve
```

Send JSON Lines requests:

```json
{"id":1,"method":"call","command":"render.settings","input":{}}
{"id":2,"method":"call","command":"world.spawn","input":{"name":"Player"}}
{"id":3,"method":"call","command":"render.visible","input":{"width":1280,"height":720}}
{"id":4,"method":"call","command":"render.configure","input":{"center":[0,0],"vertical_span":15,"radius":0.2,"background":[0.01,0.02,0.04,1]}}
```

The settings command returns the camera center, vertical world span, shared sprite radius and background RGBA. The visible command counts instances without initializing a GPU. All current entities render with a deterministic palette based on their ID. Render settings are separate from World checkpoints and are not restored by world.rollback.

## Limitations

No textures, meshes, depth buffer, materials, lighting, render graph, GPU profiling, GPU capture or real-time external command transport yet. No GPU hardware is required for the CPU tests; desktop presentation needs a manual hardware smoke test. The sandbox is not a game editor. The fixed buffer supports the current runtime maximum of 100,000 entities; the full ECS and GPU performance have not yet been benchmarked together.

## 3D foundation (v0.6)

Both backends share surface/device initialization and resize/acquisition handling. The 3D path uses glam for right-handed perspective and transform math, a persistent indexed cube mesh (24 vertices, 36 indices), one native instance buffer, a camera uniform and a depth attachment. Each instance contains a model matrix and a color. Directional diffuse/specular lighting and distance fog are implemented in WGSL; there is no PBR, shadow pass or transparency yet.

Mesh3d is an optional typed ECS component named mesh3d. Its fields are translation (XYZ), rotation_y (radians), scale (positive XYZ) and color (linear RGBA; alpha currently ignored by the opaque pipeline). It is included in world checkpoints. Camera3d is an independent service. The existing 2D position and velocity remain unchanged and do not drive 3D transforms. The 3D demo animates its native mesh column at fixed simulation ticks; no general 3D physics or transform hierarchy is provided.

The CLI render feature registers both render plugins. In a fresh serve session:

```json
{"id":1,"method":"call","command":"render3d.initialize","input":{}}
{"id":2,"method":"call","command":"world.spawn","input":{"name":"cube"}}
{"id":3,"method":"call","command":"world.set_component","input":{"id":1,"component":"mesh3d","value":{"translation":[0,1,0],"rotation_y":0,"scale":[1,1,1],"color":[0.1,0.6,0.8,1]}}}
{"id":4,"method":"call","command":"render3d.count","input":{}}
```

Initialization registers the component once per world. The command-based scene and graphical example run in separate processes. Native callers can use register_meshes, Mesh3d, Frame3d and Renderer3d directly without a model or network. All currently registered meshes use the same cube geometry; extraction has no 3D frustum culling yet. The 218-mesh demo is a visual smoke test, not a performance benchmark.

## v0.12 update

The 3D renderer now culls instance bounds against six clip planes before upload, packs visible instances in a reused CPU vector and submits one instance upload per frame. Culling is enabled by default and can be disabled for comparison. See [performance.

## v0.14 update

The optional directional shadow depth pass uses a separate instance stream, so camera culling does not remove off-camera casters. See [shadows.md](shadows.md).

## Resource preflight and accounting (v0.67)

GPU mesh creation validates the entire supplied Asset before allocating/uploading. Dynamic vertex updates use the same vertex validation and still recompute culling bounds; topology is unchanged. Renderer3d::mesh_payload_bytes counts live vertex/index buffers, decoded RGBA textures (including fallback texels) and material uniform bytes across current handles. This is logical payload, not GPU VRAM telemetry: render targets, staging/instance buffers, driver allocations and submitted-work retention are excluded. Existing GPU upload, replacement and extension execution require physical acceptance. Suggested smoke: launch play_project with desktop-audio, desktop-gamepad and desktop-gltf-skin separately, exercise resize/minimize/restore, repeated reset and actual texture/skin rendering, and run scene3d with the native extension toggle.

## Transparent effects

`axiom_render::effects::EffectFrame` is what a host asks `Renderer3d` to draw after the opaque scene (`effects_mut()`, refilled per view because billboards face its camera): alpha-blended and additive triangles (`EffectVertex` with a shape — solid, glow, ribbon, ring, disc — built with `billboard` and `ribbon`), lens flares, projectors and the ids of Visual Effects. When the frame has effects the opaque pass keeps its depth; then, inside the opaque frame pass and before bloom (so HDR colours bloom), the renderer encodes: a projector pass (a full-screen triangle per projector reconstructing world positions from the depth, which is bound as an unfilterable float texture so the GL backend can read it), a transparent pass (depth tested, not written; alpha first, additive on top, then Visual Effects) and a lens flare pass whose vertex shader samples the depth around the source for occlusion. `step_visual_effects(dt, &[VisualEffectDraw])` advances GPU particles once per game frame in a compute shader (ring-buffer spawning, gravity, drag, noise, swirl); effects not listed are released. `upload_effect_texture` loads projector images. Limits: 131 072 effect vertices per blend mode, 16 flares, 32 projectors, 16 Visual Effects of up to 131 072 particles, 32 effect textures. `RenderStats::effect_draw_calls` counts the effect draws. These passes are not separate `FramePass` entries of the frame plan. The game-side components and their simulation are in `axiom_game::effects` (see wasm-plugins.md).
