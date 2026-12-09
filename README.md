# Axiom

**The Agent-Native Game Engine.**

Fast by design. Composable by nature. Built for humans and AI agents.

Axiom is an experimental open-source Rust game engine designed to be inspected, controlled and extended by external AI agents. Inspired by the composable architecture of DeepSeek Harness, it treats engine capabilities as discoverable services rather than a fixed collection of AI tools.

AI is a development interface, not a gameplay requirement.

The planned authoring environment composes default system plugins (viewport, inspector, explorer, animator and other tools) over a shared native engine. Users may replace a default tool with a compatible custom plugin. Native role selection and exact contract revisions are available in axiom-core. The authoring plugin manager and tool-specific contracts remain future work; see the [core closeout plan](docs/core-closeout.md).

## Principles

- Performance first — no model calls on the frame-critical path.
- Everything is a plugin — explicit contracts and composition.
- Everything is inspectable — discoverable commands and schemas.
- Everything is programmable — structured operations and results.
- Optional harness — shipping games should not require an AI runtime.

## Quick start

Install stable Rust, then:

```sh
cargo test --workspace
cargo run -p axiom-cli -- inspect
cargo run -p axiom-cli -- call core.ping '{}'
cargo run -p axiom --example hello_plugin
```

Single CLI calls start a fresh engine. For a persistent headless world, run:

```sh
cargo run -p axiom-cli -- serve
```

Send one JSON request per line (including from PowerShell or an agent subprocess):

```json
{"id":1,"method":"call","command":"world.spawn","input":{"name":"ship","velocity":[60,0]}}
{"id":2,"method":"call","command":"world.step","input":{"steps":60}}
{"id":3,"method":"call","command":"world.get","input":{"id":1}}
```

The position will be approximately [60, 0]. See [the local protocol](docs/protocol.md) for discovery, component mutation and response formats.

## Development status

**Pre-alpha / v0.84 Hierarchy drag-and-drop.** The engine now has a model-independent agent session loop, exact command permissions, filtered context, event logs, independent finish checks and a replaceable model interface. An optional HTTP adapter supports compatible Chat Completions endpoints. The runtime and core have no model dependency.

Try the scripted agent offline (PowerShell):

```powershell
Get-Content examples/agent/move-ship.jsonl | cargo run -p axiom-cli -- agent serve examples/agent/move-ship.json
```

The Harness remains optional; no model is required for development. See [Agent Harness](docs/harness.md) for the deferred live-model integration.

## WASM plugins

Extend the engine without rebuilding it. A plugin is a sandboxed WebAssembly module with a manifest; its commands become ordinary engine commands for the CLI, agents and the editor, it can add editor panels (including node graphs) and it can be hot-swapped while the engine runs.

```sh
rustup target add wasm32-unknown-unknown
cargo run -p axiom-cli -- plugin build examples/plugins/state_graph plugins
cargo run -p axiom-cli -- plugin approve plugins state_graph
cargo run -p axiom-cli -- --plugins plugins call state_graph.add_state '{"name":"Idle"}'
```

`axiom plugin new <dir> <id>` scaffolds a plugin. See [WASM plugins](docs/wasm-plugins.md) for the manifest, capabilities, contracts, ABI and UI panels.

## GPU sandbox

```sh
cargo run -p axiom-render --features gpu --release --example sandbox
```

A desktop window displays 2,500 moving entities with a native GPU instancing pipeline, camera controls and FPS statistics. Space pauses, arrows pan, +/- zoom, Home resets the camera and Esc exits.

Run the 3D sandbox:

```sh
cargo run -p axiom-render --features gpu --release --example sandbox3d
```

The scene contains 218 instanced cubes (floor tiles and rotating columns), a perspective camera, depth testing and directional lighting. Left/right orbit, up/down or +/- zoom, Space pauses, Home resets and Esc exits.

See [rendering](docs/rendering.md) for the graphics architecture, feature flags and current limits. Full glTF compatibility, external HDR environment import, cascaded shadows, general rigid-body physics, arbitrary runtime schemas, parallel scheduling, live asynchronous agent orchestration, dynamic native plugins and advanced editor features remain planned.

## Physics sandbox

```sh
cargo run -p axiom-render --features gpu,physics --release --example physics3d
```

108 dynamic boxes fall, collide and settle on a static floor. Press R to restore the initial checkpoint. Add -- --mixed to the command to compare 54 spheres and 54 boxes falling on the same floor. Add -- --rolling instead for six textured spheres with optional angular dynamics. Press Space to start the paused demo. Add -- --ccd for a paused two-sphere tunneling comparison; N advances exactly one tick, R resets. The headless fixed-step solver supports box/box, sphere/sphere and sphere/box contacts, with opt-in solid-sphere rotation and friction torque, not general rigid-body dynamics. See [physics](docs/physics.md) for its API and limitations.

## Asset sandbox

```sh
cargo run -p axiom-render --features gpu --release --example asset3d
```

25 instances of a bundled OBJ model with a file-backed color texture, loaded through the native asset cache. Use `-- <asset-root> <manifest.json>` to load your own asset. See [assets](docs/assets.md).

## Scene sandbox

```sh
cargo run -p axiom-render --features gpu --release --example scene3d
cargo run -p axiom-cli --features scene -- scene validate assets/scenes/demo.json
```

A versioned scene document with two parent groups, 30 renderable child nodes, two distinct mesh/material batches and cached hierarchical transforms. See [scenes](docs/scenes.md) for editing and saving.

## PBR material gallery

```sh
cargo run -p axiom-render --features gpu --release --example scene3d -- assets assets/scenes/materials.json
```

Nine spheres compare metallic and roughness values. J/K rotates the directional light, I/O changes intensity, Space pauses the camera. Existing assets without a pbr block retain legacy lighting. See [materials](docs/materials.md).

## Directional shadows

```sh
cargo run -p axiom-render --features gpu --release --example scene3d -- assets assets/scenes/shadows.json
```

A receiver plane, four PBR spheres and a legacy pyramid demonstrate the optional 2048² directional shadow map and 3x3 PCF. T toggles shadows, J/K changes light direction. The editor has a Shadows toggle; other render examples leave shadows disabled. See [shadows](docs/shadows.md).

## Point and spot lights

```sh
cargo run -p axiom-render --features gpu --release --example scene3d -- assets assets/scenes/shadows.json assets/lighting/gallery.json
```

Two colored point lights and a green spotlight illuminate the receiver scene. L toggles local lights; I/O adjusts the directional light. The editor accepts an optional trailing `--lights assets/lighting/gallery.json`. See [lighting](docs/lighting.md).

## HDR and bloom

```sh
cargo run -p axiom-render --features gpu --release --example scene3d -- assets assets/scenes/bloom.json --hdr
```

A fixed camera shows three emissive spheres and one matte reference. B toggles the halo, H toggles the optional HDR path, U/Y adjusts exposure. The window title shows current state. The previous direct surface path remains default. See [post-processing](docs/postprocess.md).

## Studio environment lighting

```sh
cargo run -p axiom-render --features gpu --release --example scene3d -- assets assets/scenes/studio.json assets/lighting/studio.json --ibl
```

Four spheres compare polished, satin and rough metal against a dielectric reference under a baked procedural studio environment. E toggles environment lighting, N/M rotate the environment, and Home resets. See [environment lighting](docs/environment.md).

## Normal maps

```sh
cargo run -p axiom-render --features gpu --release --example scene3d -- assets assets/scenes/normal-maps.json assets/lighting/normal-maps.json --hdr
```

Two identical two-triangle planes use the same material except for a tangent-space normal map on the right. G toggles normal mapping, J/K rotates the light. The editor has a Normal maps toggle. See [normal maps](docs/normal-maps.md).

## Import a glTF or GLB model

```sh
cargo run -p axiom-assets --features gltf-import --release --example import_gltf -- assets/gltf/demo.gltf imported-demo
cargo run -p axiom-editor --bin axiom-editor-legacy --features desktop --release -- imported-demo imported-demo/scene.json --ibl
```

The optional Rust importer converts a static glTF 2.0 scene to native assets and an editable hierarchy. Use a new output directory. Supports opaque triangle meshes, base-color and normal textures, scalar PBR factors, shared meshes and positive uniform transforms. See [glTF import](docs/gltf-import.md) for limitations and Blender export settings.

## Audio

```sh
cargo run -p axiom-audio --features output --release --example spatial_audio
```

Four generated tones demonstrate left, center, right and distance attenuation. A game-to-device demo uses the same native lifecycle and audio bindings:

```sh
cargo run -p axiom-game --features device-audio --release --example game_audio_device
```
 The headless mixer supports WAV clips, looping, bounded voices and reflected audio controls; the CPAL output adapter is optional. Linux output builds require ALSA development headers. See [audio](docs/audio.md).

## Animation

```sh
cargo run -p axiom-editor --bin axiom-editor-legacy --features desktop --release -- assets assets/scenes/animation.json --animation assets/animations/demo.json --ibl
```

Play or scrub a transform clip in the Animation window. The preview does not edit the source scene. See [animation](docs/animation.md).

## Physics queries

```sh
cargo run -p axiom-physics --release --example physics_queries
```

Read-only raycast, sphere overlap and sphere cast queries are exposed to native Rust and reflected commands. See [physics queries](docs/physics.md#v028-physics-queries).

## Project snapshots

The default editor uses native Open and Save dialogs and the `.ascene` filename extension. The JSON snapshot contents remain unchanged; existing `.axiom.json` files can still be opened.

Save new project in the desktop editor writes one versioned authoring snapshot, including scene, visual settings, game rules, animation and camera. Reopen with `cargo run -p axiom-editor --bin axiom-editor-legacy --features desktop --release -- assets --project edited.axiom.json`. Asset files remain in the explicitly supplied root. The native `axiom-project` crate also validates and roundtrips snapshots without desktop, GPU, audio output or a model:

```sh
cargo run -p axiom-cli --features project -- project validate assets edited.axiom.json
cargo run -p axiom-cli --features project -- project roundtrip assets edited.axiom.json copy.axiom.json
```

See [project snapshots](docs/project.md) and the [core readiness review](docs/core-readiness.md).

## Desktop editor

```sh
cargo run -p axiom-editor --features desktop --release
```

The Asset Browser scans native manifests in the active asset root, searches by path, loads resources on demand and adds nodes without restarting. The Appearance window provides live shared material editing, directional and local light controls, and a non-overwriting appearance sidecar. See [appearance editing](docs/editor.md#v020-appearance-editor).

Open the bundled scene with a GPU viewport, hierarchy, inspector, loaded asset list, validated edit transactions, undo/redo and non-overwriting Save As. Use `-- assets edited-scene.json` to open a saved scene. See [editor](docs/editor.md). No model is required.

## Scripted gate demo

```sh
cargo run -p axiom-game --features desktop --release --example collect -- assets assets/scenes/gate.json assets/games/gate.json
```

Hold D to collect the key, remove the gate and reach the exit. R resets the world and rule history. Version-2 game rules contain typed proximity/timer triggers, score guards, actions and a bounded event log. See [game scripting](docs/scripting.md).

## First playable game: Collect

```sh
cargo run -p axiom-game --features desktop --release --example collect
```

Move the blue player with WASD, collect eight textured gems, avoid the walls and restart with R. Space pauses and Esc exits. The game uses a saved authoring scene, native ECS, box physics, sampled input, the shared Application lifecycle and the existing multi-mesh renderer. No editor or LLM is required. See [game framework](docs/game.md).

Try the [component and checkpoint workflow](docs/protocol.md#extend-and-restore-the-world). Run the CPU baseline with:

```sh
cargo run -p axiom-runtime --release --example benchmark
```

This measures only the built-in movement loop, not a complete game or a comparison with other engines.

## Performance tools

```sh
cargo run -p axiom-render --release --example visibility_bench
cargo run -p axiom-physics --release --example physics_bench
cargo run -p axiom-render --features gpu --release --example stress3d
```

The 3D stress viewer supports 1k/10k/100k instances (keys 1/2/3) culling comparison (C) and presentation-mode toggle (V). The editor exposes CPU timings, visibility, draw calls, upload bytes and optional asynchronous GPU opaque-pass timings. See [performance](docs/performance.md). See the [initial measured baseline](docs/performance.md#initial-windows-baseline-v012) for local results and caveats.

Read the [architecture](docs/architecture.md), [roadmap](ROADMAP.md) and [contributing guide](CONTRIBUTING.md).

## Native ECS queries

Native systems can borrow distinct typed component columns and visit their
intersection without allocating or serializing data. See [runtime queries](docs/runtime-queries.md).

```sh
cargo run -p axiom-runtime --release --example query_bench
```

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.

Run a native standalone project without the editor:

```powershell
cargo run -p axiom-project --features desktop --release --example play_project
cargo run -p axiom-project --features desktop --release --example play_project -- assets edited.axiom.json
```

Play the bundled Gate project with real device audio (optional):

```powershell
cargo run -p axiom-project --features desktop-audio --release --example play_project -- --audio
```

Native skinning and audio in the same standalone Gate player:

```powershell
cargo run -p axiom-project --features desktop-audio --release --example play_project -- --audio-skin
```

Headless integrated saved-project acceptance and CPU tick timings:

```powershell
cargo run -p axiom-project --features verification --release --example verify_core
```

Native ECS state can be saved and restored into a host-configured world without deserializing native systems or plugin code. See [world state](docs/world-state.md).

Optional physical controller support:

```powershell
cargo run -p axiom-project --features desktop-gamepad --release --example play_project -- --gamepad
```

Import and display the bundled skinned glTF fixture in the standalone Gate host:

```powershell
cargo run -p axiom-project --features desktop-gltf-skin --release --example play_project -- --gltf-skin assets/gltf/skin.gltf 2 0
```

Independent native game example (no editor, demo objective, GPU or model required):

```powershell
cargo run -p axiom-project --release --example native_arena
cargo run -p axiom-project --features desktop --release --example native_arena -- --desktop
```

Reproducible CPU workload and logical resource payload report:

```powershell
cargo run -p axiom-project --release --example core_bench
```

For a shipping-style native arena package and dependency audit, see [standalone-game.md](docs/standalone-game.md). CI packages a native executable, explicit project and its minimal asset tree and runs it outside the checkout.

Core closeout status and final acceptance: [Core Ready checklist](docs/core-acceptance.md). Builds use the pinned Rust toolchain in rust-toolchain.toml and committed Cargo.lock; initial toolchain/dependency installation may require network access, but shipped game execution does not.

## First system plugin: UI (v0.71)

```powershell
cargo run --locked -p axiom-editor --features desktop --release
```

The default editor opens an empty native window with File and About menus (Russian labels), a project picker, non-overwriting Save Project and live theme/scale settings. The About menu opens the repository in the system browser. The previous all-in-one validation editor remains available as `--bin axiom-editor-legacy`. See [system-ui.md](docs/system-ui.md). The maintainer explicitly started authoring while physical core acceptance remains open; this version is not a Core Ready certification.

Settings now has General and Plugins sections. The inventory includes only host-declared providers; required system roles are always enabled and locked, optional native providers use saved restart-time selection. See [system-ui.md](docs/system-ui.md).

Settings opens in a separate native, resizable top-level window. Its plugin list fills the remaining client area and scrolls only when necessary. Closing Settings does not close the editor.

Scene View is the required replaceable native scene_view role. The default editor shows a perspective 3D scene, world grid and axes, orbit/pan/zoom and the Grid toggle. Home remains a keyboard shortcut. Project objects and asset materials are rendered through Renderer3d. Settings remains a separate native window. Only main is used for new development; the old branch can be deleted after its identical head is confirmed.

Hierarchy is a required replaceable system role. Its resizable left panel lists the authored project tree, with expandable children and synchronized single-object selection in Scene View. No extra object-editing buttons.

Right-click in Scene View or Hierarchy to open the shared Add Object menu. The separate native catalog offers Empty Object, 3D, 2D and Canvas categories. Native primitives and explicit empty nodes are saved in the project; Canvas is unavailable until a UI renderer exists.

Inspector and Project Explorer are separate required replaceable roles. Inspector edits the selected object's name and local transform (rotation displayed in degrees, uniform scale) or shows selected resource metadata. Project Explorer browses actual resource folders and files in a resizable bottom panel. Folder double-click navigates; single-click on a file selects it. No import or destructive filesystem actions.

## Orb Run sample game

Open `assets/projects/orb-run.ascene` with the `assets` root in the editor. Collect three orbs and reach the green exit. Build the standalone desktop executable with `cargo build --locked -p axiom-project --features desktop --release --example orb_run`. See [standalone-game.md](docs/standalone-game.md) for verification and packaging.

File > Build Project packages the current authoring snapshot as a standalone generic player, with only its referenced assets. Scene View Play/Stop runs the same native runtime inside the viewport, with or without serialized game rules. See [standalone-game.md](docs/standalone-game.md).
