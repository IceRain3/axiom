# Roadmap

Milestones are goals, not release dates.

## Development order (maintainer direction)

- [ ] Complete and review the native engine foundation (runtime, graphics, lighting, assets, physics, audio, animation, game behavior, persistence and discoverable APIs). Existing desktop work is a verification host.
- [ ] Agree on the revised authoring-tool task plan after core readiness.
- [ ] Compose the viewport, inspector, explorer, animator, code editor and other agreed authoring tools as default **system plugins**. Required tool roles must have a compatible provider; user plugins may replace default providers. Keep authoring tools out of headless/shipping builds.
- [ ] Support optional extensions and explicit selection of compatible replacement providers without changing core services.

The roster, replacement contracts and lifecycle policy are planned, not implemented. Prioritize a working end-to-end game runtime before expanding the authoring tool suite. Advanced features should be driven by demonstrated engine needs rather than version targets. Further UI feature expansion is deferred until the core review.

## Sandboxed extensions (new_core)
- [x] Core command bus: handlers and plugin hosts call other commands with bounded nesting
- [x] `axiom-wasm`: manifests, wasmi sandbox (fuel, memory, no WASI), capability allowlist with host approval
- [x] Provider selection per namespace, dependency order, skipped/faulted reporting without stopping the engine
- [x] Role contracts with structural checks and behavioural tests
- [x] Hot reload with state transfer and rollback; restart; per-plugin persistent data stored in projects
- [x] Guest SDK with native mock host; example plugins (counter role provider, state graph tool)
- [x] CLI: `plugin new/build/check/list/approve`, `--plugins` for serve/inspect/call/agent
- [x] Editor: plugin menu, declarative panels, host-drawn node graphs, hot reload
- [ ] Physical verification of editor panels and graph interaction on maintainer hardware
- [x] Replaceable editor tools: `hierarchy_view` role with project commands, host-drawn tree and WASM example (pilot)
- [x] Same pattern for inspector, explorer and the camera, collider, script and material sections; plugin management in Settings
- [x] WASM examples for the collider, script and material sections
- [x] Editor tools are WASM only; the native host keeps ui, scene_view, project_session and builder
- [x] `axiom-editor --control-stdio` drives the running editor; the legacy editor was removed
- [x] Demos removed: one template scene in assets/Templates, test fixtures in testdata/, `axiom plugin build-all`
- [ ] Optional wasmtime backend if interpreter performance becomes a measured limit

## Foundation
- [x] Cargo workspace and public engine facade
- [x] Static plugin registration and dependency checks
- [x] Typed service registry
- [x] Discoverable JSON command descriptors and local CLI
- [x] Read/write command handlers, plugin dependencies, command describe and immutable observe API
- [x] Harness verification restricted to registered read commands
- [x] Reflection and immutable observation verified on Windows; all 130 tests passed
- [ ] Richer command capability policies
- [ ] Verify CI, lock dependencies and establish reproducible builds

## Headless engine
- [x] Fixed-layout world and deterministic test scenarios
- [x] Explicit simulation steps and bounded entity inspection
- [x] Commands for discovering and mutating built-in components
- [x] Dense typed optional component columns and reflection
- [x] Session-local primitive component registration and all-of queries
- [x] In-memory checkpoints and sequential native system schedule
- [x] CPU movement baseline benchmark example
- [x] Native two-column typed intersections and disjoint read/write access (v0.43 implementation)
- [ ] Verify native queries and measure dense/sparse workloads
- [ ] Arbitrary runtime component schemas, wider joins and parallel scheduling as needed
- [ ] Memory benchmarks and reproducible performance results

## Agent harness
- [x] Persistent stdio JSON Lines session and structured errors
- [x] Host-owned exact command allowlist and bounded decision turns
- [x] Filtered model context, event log and pluggable Model interface
- [x] Independent JSON Pointer finish checks and scripted offline scenario
- [x] Optional Chat Completions HTTP adapter
- [ ] Verify live provider compatibility and model quality benchmarks
- [x] Opt-in desktop stdio bridge with one outstanding request and shared live visual values
- [x] Validated atomic visual patch, read-only observation and guarded last-edit undo
- [x] Live visual edit accepted by Windows editor on RTX 5070; all 134 tests passed
- [x] Live scene inspection and atomic node edit batches with revision guards and shared editor history
- [x] Live scene edit verified on RTX 5070; all 137 tests and three-platform CI passed
- [x] Versioned project snapshots with scene, full visual state, rules, animation, camera and node ID watermark
- [x] Project snapshot saved and reopened on Windows / RTX 5070; all 141 tests passed
- [x] Live game rule replacement, revision guards, single rule undo and isolated deterministic simulation probes
- [x] Live game verification reached victory at tick 83 on Windows; all 145 tests passed
- [x] Shared typed headless game probe, reflected game.probe and CLI file-based probe; editor delegates to native API
- [x] Headless gate verification matched editor on Windows; v0.34 three-platform CI passed
- [x] Headless animation clip registration, explicit playback control, read-only pose sampling and CLI adapter
- [x] Animation sampling matched expected world poses on Windows; all 151 tests passed
- [x] Native action input with signed analog values, tick edges, validated remapping and reflected commands
- [x] Input action demo matched all tick states, all 157 tests passed, desktop collect launched on RTX 5070
- [x] Native game audio bindings for live positions, removed emitters, script event cues and reset epochs
- [x] Native audio integration matched event ticks and nonzero PCM peaks; all 160 tests and three-platform CI passed
- [x] Two-clip local transform blending with independent sample times, shortest-arc rotation and headless reflection
- [x] Blended animation pose matched expected transforms on Windows; all 165 tests and three-platform CI passed
- [x] CPU-validated WGSL shading extension with transactional direct/HDR pipeline replacement and built-in reset
- [x] Custom mesh shader activated and reset repeatedly on RTX 5070; all 168 local tests passed
- [x] Native render dependency graph and executable cached frame plan for shadows, opaque, bloom, composite and overlay
- [x] Graph-driven GPU rendering verified on RTX 5070; all 173 local tests passed
- [x] Explicit native Application lifecycle, ordered plugin hooks, bounded fixed updates, pause and reverse cleanup; input/world integration
- [x] v0.41 three-platform CI passed; Windows CI ran 180 all-feature tests
- [x] Core readiness review of key native boundaries; see review
- [ ] Verify v0.42 native project model and headless asset-aware validation on all platforms
- [ ] Verify lifecycle example on local hardware and complete integrated core acceptance before authoring-system plugin work
- [ ] Multi-session lifecycle, durable history and asynchronous frame-safe transport
- [ ] Fine-grained capability permissions, OS sandbox and extensible verification
- [ ] Dynamic plugin creation and build/test integration

## Graphics and beyond (current)
- [x] Optional desktop GPU backend, 2D instancing, camera and keyboard input
- [x] Inspectable render settings and CPU visibility extraction
- [x] 2D demo launched on Windows / NVIDIA RTX 5070
- [x] Perspective 3D camera, typed mesh components, indexed cube instancing and depth buffer
- [x] Basic directional lighting and interactive 3D sandbox
- [x] 3D demo launched on Windows / NVIDIA RTX 5070
- [x] Optional metallic/roughness PBR materials, directional light settings and material gallery
- [x] Optional directional shadow depth pass, PCF, editor toggle and receiver gallery
- [x] Shadow viewer and editor launched on Windows / NVIDIA RTX 5070; toggling confirmed
- [x] Bounded point and spot lights, validated lighting document and gallery
- [x] Local lighting viewer launched and toggled on RTX 5070; visual quality not established
- [x] Solo-light comparison controls, optional scene-linear HDR target, exposure, bloom and editor controls
- [x] HDR viewer launched on RTX 5070 and all 73 tests passed; visual quality not established
- [x] Procedural studio cubemaps, diffuse convolution, GGX roughness prefilter and editor IBL controls
- [x] Studio viewer launched on RTX 5070 and all 76 tests passed; visual quality not established
- [x] Optional tangent-space normal textures, derivative tangent frame, material metadata and comparison scene
- [ ] Verify environment/post-processing/normal map quality and performance on desktop hardware
- [ ] Cascaded shadows, external HDR environments, BRDF LUT, normal-map mipmaps and advanced postprocessing
- [x] Headless translational box physics, contact impulses and rollback
- [x] Optional physics visualization and reflected commands
- [x] Physics demo launched on Windows / NVIDIA RTX 5070
- [x] Add repeatable headless collision benchmark
- [x] Record initial collision workload measurements
- [x] Sphere/sphere and sphere/box narrowphase, reflected collider shape and mixed demo
- [x] Mixed collider demo launched on RTX 5070; all 110 tests passed; box-only benchmark recorded
- [x] Opt-in sphere angular state, inertia, friction torque, angular impulse and rolling demo
- [x] Rolling demo launched on RTX 5070; all 115 tests passed and box-only benchmark recorded
- [x] Opt-in swept sphere/static AABB CCD with earliest impact and bounded continuation
- [x] CCD comparison matched expected positions/velocities on Windows; all 121 tests passed
- [x] Native and reflected raycast, sphere overlap and sphere cast with bounded results
- [x] Query demo returned expected hits and unchanged tick on Windows; all 127 tests passed
- [ ] Spatial acceleration and additional cast shapes
- [ ] Oriented/general colliders, box angular dynamics, dynamic-body CCD and joints
- [x] OBJ import, PNG/JPEG/PPM textures, material manifests and CPU asset cache
- [x] Textured GPU instancing and asset metadata
- [x] Bundled OBJ demo launched on Windows / NVIDIA RTX 5070
- [x] Multiple mesh/material batches and versioned scene hierarchy
- [x] Local/world transforms, scene validation and JSON roundtrip
- [x] Scene viewer, validation and file roundtrip verified on Windows / NVIDIA RTX 5070
- [x] Desktop editor foundation with GPU viewport, hierarchy, inspector, asset list and undo/redo
- [x] Desktop editor launched and object edits verified on Windows / NVIDIA RTX 5070
- [x] Persistent inline parent/asset selection and stable hierarchy widget IDs
- [x] Instantiate authoring scenes into independent play worlds with native physics
- [x] First playable collect demo: WASD, pickups, score, victory and checkpoint reset
- [x] Playable demo launched and selection fix verified on Windows / NVIDIA RTX 5070
- [x] Depth-first editor hierarchy and collapsible groups verified locally
- [x] Viewport bounds picking, axis drag tools and isolated Play/Stop for Collect rules
- [ ] Verify viewport interaction and Play/Stop on desktop hardware
- [ ] General game scripting, editor audio integration, exact triangle picking and advanced transform gizmos
- [x] Normal-map viewer launched on RTX 5070 and all 78 tests passed
- [x] Optional static glTF/GLB conversion, hierarchy, material factors and base/normal images
- [x] Bundled glTF converted and opened in Windows editor; all 81 tests passed
- [ ] Test external Blender exports (deferred)
- [x] Live shared scalar material editing, light rig editing and explicit appearance sidecar
- [x] Appearance editor launched on RTX 5070; all 85 tests passed; basic interaction reported working
- [x] Bounded manifest catalog, search, on-demand GPU loading and asset insertion
- [x] Asset Browser verified on Windows / RTX 5070; all 87 tests and three-platform CI passed
- [ ] Unified appearance undo/redo and per-node overrides
- [x] Headless audio mixer, bounded WAV clips and voices, positional stereo, reflected commands and optional CPAL output
- [x] Audio demo completed at 48 kHz stereo on Windows; all 94 tests and three-platform CI passed
- [ ] Integrate live audio sources into editor/game
- [x] Validated transform clips, quaternion interpolation, playback and editor timeline preview
- [x] Animation preview verified on Windows / RTX 5070; all 99 tests passed
- [x] Native two-clip transform blending
- [ ] Skeletal animation, animation state machines and keyframe authoring
- [x] Typed version-2 game rules, proximity/timer triggers, actions, event history and reset
- [x] Gate demo launched on RTX 5070 and all 103 tests passed; headless progression/reset verified
- [ ] Repeatable events, native system extension and richer scripting
- [ ] External OBJ compatibility testing, full glTF support and mipmaps
- [x] Render graph dependency compilation and built-in pass dispatch
- [ ] Custom graph pass registration and transient resource allocation
- [x] Conservative 3D frustum culling, reused packed instance buffer and render counters
- [x] CPU phase timings, optional asynchronous GPU opaque-pass timestamps and editor stats
- [x] 1k/10k/100k rendering stress viewer and headless culling benchmark
- [x] Record initial Windows / RTX 5070 baseline and implement diagonal culling fast path
- [x] Record v0.12.1 culling improvement and uncapped stress results on Windows
- [ ] Benchmark broader workloads and adaptive culling
- [ ] Agent-accessible debugging and profiling
- [ ] Advanced editor features, plugin ecosystem and optional dynamic extension loading

## Native game runtime
- [x] GamePlugin drives the actual playable world through Application and sampled InputPlugin; desktop Collect/Gate uses the same runtime.
- [x] Start a validated project as a headless game, with pause/reset and read-only live status.
- [ ] Verify desktop runtime on physical GPU; integrate animation and device audio, and generalize game rules and extensions.

## Resource lifetime (v0.45)
- [x] Explicit CPU asset reload and unload, root-scoped cache keys, retained immutable Arc snapshots.
- [x] Bounded GPU mesh pool with nonrecycled handles, explicit unload and replacement.
- [ ] Verify device resource replacement on hardware; add memory budgets, mipmaps, async streaming and richer import as needed.

## Native game audio output (v0.46)
- [x] Reuse native game audio bindings for CPAL output without a second mixer; bounded command packets and retry-safe event cursors.
- [ ] Verify actual device playback and recovery on hardware; persistent audio authoring and broader game integration remain planned.

## Native game extensions (v0.47)
- [x] Atomic native system ordering with before/after constraints and deterministic registration-time compilation.
- [x] Trusted game setup for custom typed components and systems in the playable world, included in reset checkpoint.
- [ ] Measure workloads before implementing parallel execution; generalize gameplay, persistence and device integrations.

## Runtime transform animation (v0.48)
- [x] Compile transform clips against fixed scene topology; reuse matrix buffers during sampling.
- [x] Drive native game pose, non-body positions, render extraction and triggers from fixed game ticks, including reset.
- [ ] Skeletal skinning and multi-clip runtime transitions remain separate work.

## Native render extensions (v0.49)
- [x] Register/remove bounded native color attachment passes in the compiled frame graph before postprocessing or before UI.
- [ ] Verify custom GPU passes on hardware and expand resource descriptors/physical scheduling only as needed.

## Physics collision layers (v0.50)
- [x] Symmetric contact/CCD masks and independent layer-filtered native spatial queries.
- [x] Authorable collision memberships and masks in game rules; default behavior preserved for old JSON.
- [ ] General oriented rigid bodies, joints and contact events remain future work.

## Standalone project player (v0.51)
- [x] Reusable optional native desktop host; direct launch of saved game projects with authored camera and appearance.
- [x] Construct projects using actual manifest defaults, no GUI required.
- [ ] Physical GPU/gameplay and audio-device integration acceptance, packaging and user-facing player controls remain to verify.

## Native input edges and desktop bindings (v0.52)
- [x] Preserve short activation/release transitions between simulation samples and clear them on reset.
- [x] Configurable keyboard and mouse button mappings in the reusable native desktop host.
- [ ] Gamepad discovery, relative pointer/scroll axes, text input and persisted device profiles remain future work.

## Standalone game audio (v0.53)
- [x] Explicit bounded audio definition, WAV/tone preparation, shared headless/device binding path and optional standalone player audio.
- [ ] Physical audio output and device-loss recovery; persistent editor integration remains deferred.

## Native mesh skinning (v0.54)
- [x] Bounded four-influence CPU skinning, inverse-bind transforms, reusable pose buffers and GPU vertex updates with refreshed culling bounds.
- [x] Native desktop asset-batch skin bindings driven by game tick and reset; integrated Gate fixture.
- [ ] glTF skin/animation import, per-instance/GPU skinning and multiclips/state transitions remain future work.

## Native contact events (v0.55)
- [x] Opt-in bounded post-step collider Begin/Stay/End events, sensor overlap selection and reset handling.
- [ ] General oriented rigid bodies, joints and solver impulse/CCD event reporting remain future work.

## Integrated core acceptance (v0.56)
- [x] Start saved projects with a custom native action map and setup callback before the reset checkpoint.
- [x] End-to-end headless fixture covering save/reopen, native systems, fixed input, physics contacts, animation, skinning, render extraction and PCM audio; deterministic reset replay and CPU tick distributions.
- [ ] Physical GPU/device smoke tests, broader generic gameplay/persistence, glTF skin import and workload budgets remain open.

## Native world persistence (v0.57)
- [x] Bounded versioned world state export, transactional restore against trusted registrations, dense order and monotonic entity ID watermark preservation.
- [ ] Complete game-level save contracts for rules, animation, input, and optional plugin services; migration/version identity policy remains open.

## Game session persistence (v0.58)
- [x] Transactional session data load, authored compatibility checks, retained reset baseline, one-shot rule state, animation time and native ECS data.
- [x] Rebase contact and audio observation, clear staged input and clock debt.
- [ ] Desktop save slot UX, arbitrary plugin service state and migration policy.

## Desktop gamepad input (v0.59)
- [x] Optional native gilrs adapter, hotplug selection, validated keyboard/mouse/controller slot isolation, signed axes and button edges.
- [ ] Physical controller acceptance, multiple simultaneous players and persisted device profiles.

## Native glTF skin import (v0.60)
- [x] Root-confined glTF/GLB source reader, direct indexed native skinned geometry/materials, explicit inverse binds, selected LINEAR/STEP transform animation and desktop batch binding.
- [ ] Multi-primitive skin assets, independent channel timelines/mixed interpolation, cubic channels, GPU palette skinning, persistent imported project packages.

## Native distance joints (v0.61)
- [x] Opt-in bounded typed center-distance joints solved alongside contact iterations; authored-node setup, checkpoint and session persistence.
- [ ] General oriented bodies, joint anchors/hinges, continuous constraint collision and production-scale solver convergence.

## Oriented box physics (v0.62)
- [x] Opt-in static/dynamic box orientation, 15-axis SAT, sphere/box local-space contacts, tensor inertia and approximate single-point angular impulses.
- [x] Consistent broadphase, spatial queries, static-box sphere CCD, contact tracking and native game render orientation.
- [ ] Persistent multi-point manifolds, angular joint anchors, dynamic-shape CCD, gyroscopic integration, sleep and production-scale solver hardening.

## Native gameplay role (v0.63)
- [x] Playerless native scenes without mandatory demo objectives, custom sampled actions and typed before/after simulation hooks.
- [x] Host-selected native gameplay ID/version and extra lifecycle plugin composition from saved projects.
- [ ] Runtime-spawned visual entities and arbitrary plugin service state remain separate contracts.

## Runtime objects (v0.64)
- [x] Native gameplay spawn/despawn, typed visuals, optional physics bodies and component data in the live world; host-declared assets are preloaded by desktop host.
- [x] Session restoration and reset of runtime objects, nonrecycled IDs, validation of saved asset references.
- [ ] Runtime hierarchy changes, prefab serialization, per-object skeletal playback and dynamic audio emitters.

- [x] Independent Native Arena example: a custom fire action spawns a projectile, physics contacts score a hit and remove the projectile; load/resume and reset tested. Optional native desktop title/camera providers.

## Core closeout (agreed after v0.64)

See core-closeout.md for the finite v0.65–v0.70 plan, evidence gates and deferred features. Version numbers are targets, not proof of acceptance.

- [x] v0.65 implementation: native role selection/replacement, exact revisions, dependency ordering and preflight; CI still required.
- [x] v0.66 implementation: align project validation with game animation restrictions, validate host-declared assets before lifecycle start, reject invalid cross-contract state on save, reject input mutation after shutdown; CI required.
- [x] v0.67 implementation: shared CPU validation for native/imported geometry and material bundles before GPU allocation, explicit decoded and GPU mesh payload counters; CI and GPU acceptance required.
- [x] v0.68 implementation: bounded release distributions for ECS joins, physics/contact scaling, native visual extraction and asset decode/unload; CI runs the benchmark. Hardware GPU, allocation and local baseline measurements remain unverified.
- [x] v0.69 implementation: explicit native arena project/asset paths, custom status plugin, dependency audit and release package smoke outside the checkout on all three CI platforms; physical desktop playback still required.
- [ ] v0.70 Core Ready audit and hardware acceptance: final checklist. Pinned Rust and committed generated Cargo.lock are staged; exact locked CI and physical acceptance still required.

## Authoring phase (maintainer-approved start)

- [x] v0.71 implementation: required replaceable UI role, empty window, File/Open/Save/Settings, About/GitHub, authoritative project service; no viewport or other authoring tools. CI and physical acceptance pending.
- [ ] Next tool-specific roles to be specified separately. The physical core acceptance gate remains open; v0.70 was not certified.

- [x] v0.72 implementation: categorized Settings window, real authoring plugin inventory, locked system roles, persisted optional provider selection with dependency validation and restart semantics. CI required. No optional providers shipped yet.

- [x] v0.72.1 implementation: separate native settings window and full available-area plugin list. Direct main publication requested; CI/hardware checks not performed before publication.

- [x] v0.73 implementation: required Scene View role, perspective renderer, grid/axes, navigation, native project cube creation and mesh/material display. Direct main publication requested; CI and physical acceptance pending.

- [x] v0.74 implementation: required Hierarchy role, resizable parent-child tree, shared validated selection and scene bounds feedback. Direct main publication; CI/hardware checks pending.

- [x] v0.75 implementation: shared scene/hierarchy context action, independent native object catalog, real built-in mesh assets and persisted empty nodes. Canvas category reserved (UI renderer not implemented). Direct main publication; CI pending.

- [x] v0.76 implementation: Inspector and Project Explorer system roles, validated node edits and confined resource selection. Direct main publication, CI and physical verification pending.

- [x] v0.77 implementation: required Builder role, current-snapshot standalone packaging, Scene View Play/Stop using actual GameRuntime. Direct main publication; checks and physical acceptance pending.

- [x] v0.77.1 implementation: native project open/save dialogs and `.ascene` snapshot extension; unchanged JSON payload and legacy filename compatibility. Physical verification pending.

- [x] v0.78 implementation: shared dockable workspace, movable tool tabs, splits and floating in-editor panels. Physical interaction and CI acceptance pending.
