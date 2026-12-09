# Architecture

## Goal

Axiom is a native Rust game engine whose capabilities are discoverable and extensible by external agents. The engine is not an LLM-powered gameplay system. It must remain useful without a model or network connection.

## Foundation

- `axiom-core`: plugin composition, typed services, command metadata and execution.
- `axiom`: public facade and default capabilities.
- `axiom-cli`: JSON-capable local command interface and persistent stdio session.
- `axiom-runtime`: optional headless world plugin and fixed-step simulation.
- `axiom-harness`: optional external agent orchestration; depends on core, never the reverse.
- `axiom-render`: optional 2D/3D render state, extraction and feature-gated desktop GPU backends.
- `axiom-physics`: optional native fixed-step box physics, independent of rendering and models.

The engine core depends on neither the CLI nor an agent harness. Service registration is staged before commit; a failed registration does not modify the registry. This is not a general transaction system: command execution can mutate state and is not automatically rolled back.

## Future architecture

The control plane handles model sessions, discovery, permissions, observations and commands. The data plane runs simulation, rendering, physics and gameplay. Commands cross this boundary at explicit safe points. External calls must not block a frame.

Runtime hot paths use native typed data and do not require JSON, reflection or dynamic agent calls. Reflection and command schemas describe selected interfaces, not arbitrary memory. Native plugins are trusted code. Untrusted extensions need a separate sandbox, capability checks and resource limits.

Static Rust plugins are the trusted extension mechanism. Sandboxed WebAssembly plugins (`axiom-wasm`) are the dynamic, hot-reloadable layer for untrusted extensions; see [wasm-plugins.md](wasm-plugins.md). The harness is optional and model-independent.

## First vertical slice

1. Compose plugins and discover their commands.
2. Run a small headless world with explicit simulation steps.
3. Observe state and apply validated mutations.
4. Connect an external agent through a persistent local session.
5. Demonstrate a complete inspect, modify, execute and verify loop.

## Headless runtime

The runtime owns a dense vector of fixed-layout entities and a hash index from monotonic IDs to storage indices. Deletion swaps the last entity into the vacant slot. Built-in fields remain in this compatibility layout; optional components use typed dense columns. Fixed 60 Hz steps run synchronously on typed Rust data; there is no JSON work inside the update loop. The initial storage is array-of-structs, not an archetype or SoA layout; future changes should be driven by benchmarks. Identical inputs produce the same step sequence within a build; bitwise reproducibility across architectures is not promised.

The local CLI session holds one engine until EOF. It accepts a request, applies a command at a step boundary, and returns a response. Component reflection exposes schemas, not arbitrary Rust memory. The transport is documented in [protocol.md](protocol.md).

## ECS foundation

Each optional component has a separate dense vector of native Rust values, an entity ID vector and a hash index. A type-erased registry is used at registration, query and access boundaries; native systems downcast once and iterate typed values. Runtime declarations support bool, i64, f64, string and vec2, with a maximum of 32 custom columns. Native Rust callers can register other cloneable, serializable types with explicit schemas and validation functions. Schemas describe the contract; automatic JSON Schema validation is not implemented. Direct typed mutable access is trusted and can bypass validators.

The built-in movement system runs first, followed by native function-pointer systems in registration order. Systems read built-in entities and mutate typed custom columns. No parallel access analysis, arbitrary runtime code execution or dependency graph is implemented.

Checkpoints copy the world, registry, typed values, tick and system schedule. Rollback restores a copy without consuming the checkpoint, and preserves the high-water marks for entity and checkpoint IDs. A checkpoint does not restore other engine services, files, external effects or shared interior-mutable data in native custom types. Custom component authors must implement Clone with independent value semantics for rollback. Maximum four checkpoints; copies can be expensive in memory and time. No disk persistence or incremental snapshotting yet.

## Agent harness

The harness consumes a host-owned configuration and exposes only explicitly allowed command schemas. A replaceable model adapter receives the task and bounded recent observations and returns one structured decision. The session dispatches it to the core at a safe boundary and records a structured outcome. The host can require independent command-result checks on finish. A check failure returns feedback while turns remain; model claims alone do not mark a task verified.

The current loop is synchronous and intended for headless development, not interactive frame execution. The raw local engine API is trusted; the agent-facing session is the policy boundary. The optional HTTP adapter is outside the engine and disabled by default. See [harness.md](harness.md) for protocol and limits.

## Rendering foundation

The renderer is independent of the model harness. A RenderPlugin owns camera settings as a typed service; Frame extracts visible entities from the World with aspect-correct projection, then the optional desktop backend uploads instances to a reusable GPU buffer and draws procedural sprites. The window host owns the GPU surface and runs fixed simulation ticks separately from presentation. Render settings are discoverable through core commands; direct native frame extraction does not serialize JSON. See [rendering.md](rendering.md).

## Physics foundation

Physics registers a typed body3d column and a native system atomically. World.step advances physics at the existing fixed timestep. Body state and the system schedule participate in world checkpoints. A sweep on the X axis reduces candidate pairs; the discrete solver applies positional correction and linear contact impulses. The graphics example uses native frame extraction with authoritative physics positions without introducing a render dependency into physics. See [physics.md](physics.md) for limitations.

## Asset foundation

The axiom-assets crate imports validated OBJ geometry and file-backed color textures into immutable shared CPU bundles. A host-owned cache deduplicates loads by canonical manifest path and exposes metadata through assets.list. The 3D backend can upload one selected bundle instead of its built-in cube and draw instances with a sampled sRGB texture. Files are loaded outside the frame loop; the renderer keeps persistent GPU resources. See [assets.md](assets.md).

## Scene foundation

The axiom-scene crate owns versioned authoring documents, stable document-local node IDs, parent relationships, uniform local transforms and cached world matrices. Edits validate a complete candidate before replacing live state. The scene viewer resolves asset paths through a host-owned cache and submits distinct geometry/material batches to one GPU depth pass. Scene documents are separate from the simulation ECS and World checkpoints at this stage. See [scenes.md](scenes.md).

## Editor foundation

The optional axiom-editor application edits Scene documents through a bounded undo/redo transaction layer. It uses egui 0.31 and the existing wgpu 24 backend: the renderer draws to a clipped viewport and a trusted overlay callback encodes the UI into the same surface. Editor dependencies are outside the engine core. The editor does not run the gameplay simulation or a model. See [editor.md](editor.md).

## WASM extension foundation

`axiom-wasm` loads plugin directories (manifest + `.wasm`) into an engine before it is sealed. Each module runs in its own wasmi store with per-call fuel, a memory ceiling and no WASI, and is registered as an ordinary plugin whose commands and lifecycle hooks enter the sandbox. Engine access goes through the core command bus (`Services::call` / `Services::observe`) and is filtered by the manifest's approved capability allowlist; read commands get no engine access. Role providers must satisfy published contracts (`contracts/<role>.v<n>.json`). The `wasm` management plugin reports skipped and faulted plugins and hot-swaps modules between commands, transferring state when both versions support it. Editor panels are declarative UI trees, including host-drawn graphs, driven by the same commands agents use. `axiom-plugin-sdk` is the guest side. See [wasm-plugins.md](wasm-plugins.md).

## Current limitations

No automatic schema validation, engine-wide permissions, parallel scheduler, general 3D asset pipeline or dynamic loading yet. Agent sessions have exact-command permissions but not fine-grained argument policies or an OS sandbox. Command handlers validate their own inputs. The stdio session is for a trusted local caller, not a network service; it has no input byte limit or timeouts. Single CLI calls start a fresh process. Plugin registration checks dependencies already loaded; it does not resolve them automatically. The ECS is a foundation, not an archetype-based general-purpose ECS; queries scan entity IDs and are intended for control-plane inspection.

## Game framework foundation (v0.11)

The axiom-game crate turns a validated Scene and game-specific Rules into a separate native World. Document-local node IDs map to runtime entities, and physics bodies use resolved world positions. Game input advances fixed ticks, pickups are removed from the runtime world, and reset restores a checkpoint. Rendering consumes typed live transforms and groups them by asset. The optional desktop example does not depend on editor or harness. This is a small initial gameplay framework; generic gameplay scripting, audio and editor Play/Stop are not implemented.


## Agent-native authoring direction (v0.30)

Axiom supplies native foundations rather than prescribing every game's appearance or behavior. External development agents should be interchangeable. Prefer inspectable, validated project/engine state and composable Rust extension points to a fixed catalog of game-specific actions. Human and programmatic authoring should target the same authoritative values. A future coding workflow can edit Rust plugins, WGSL shaders and project files, build and test in a host-controlled workspace, then explicitly load verified artifacts; arbitrary native execution through reflected commands is not the extension mechanism. Keep model work off the frame thread and shipping builds independent of the harness.

The first live editor control slice is opt-in stdio, using the core command registry. A worker handles blocking I/O, parsing and output; the window event loop consumes one queued request at a safe boundary and applies a validated visual transaction to the same material/light/post/environment state read by the UI and renderer. It does not own another simulated world. No command processing occurs in ordinary frames without a request. Native command decoding, validation and response construction do occur at the boundary, so this is not a hard frame-time guarantee. See [live-control.md](live-control.md).


## Live scene authoring (v0.31)

The actual Editor instance is transferred temporarily into the reflected scene service at the window request boundary, then returned before replying. Native human and external changes share a 32-entry scene history and a monotonic session revision. Batch edits stage a candidate document and commit once after validation. External writes require the observed revision and can reference only already loaded assets. No model or I/O wait on the window thread; validation and JSON result construction are bounded control work, not a frame-time guarantee. See [live-control.md](live-control.md).


## Core-first boundary (maintainer direction, v0.34)

The native engine foundation comes first: runtime and components, graphics and lighting, assets, physics, audio, animation, game behavior, state persistence and discoverable interfaces. The present desktop editor is a validation host. Headless native capabilities must remain independent of it and of LLMs. After the foundation is reviewed for readiness, the maintainer will revise the task plan for the authoring host.

The future authoring host will compose essential tools (viewport, inspector, explorer, animator, code editor and other agreed tools) as default **system plugins**. Required tool roles need a compatible provider, not a particular implementation. A user plugin may replace the default implementation of a role or extend an existing tool through its published contract. Optional extensions remain separately configurable. All providers use the same authoritative native engine services; tools do not own separate ECS, rendering, animation or asset subsystems. Headless and shipping builds do not require authoring tools. Role identity, provider selection, dependency and compatibility checks, activation, failure recovery and lifecycle enforcement are design work for the later tool phase, not implemented features. This clarification supersedes the earlier non-replaceable system-plugin policy.

Game verification now lives in axiom-game::probe, a typed, headless function returning a structured report. The optional CLI game feature registers GameProbePlugin, which reads the Scene service and supplied rules, and the desktop adapter calls the same native function with its current revision guards. This is the intended dependency direction for future system plugins: tools consume engine services rather than own the underlying simulation algorithms.


## Native animation control (v0.35)

The animation subsystem now provides a Scene-dependent headless plugin and explicit playback commands, with read-only pose observations. Native sampling is independent of UI and retains the authored scene. This is a reusable foundation for the future default Animator system plugin, not the Animator UI itself.


## Native input (v0.36)

axiom-input maps host-defined normalized control slots into named actions. Raw events stage values; explicit sample computes one input tick and edge flags without allocations or serialization. Game logic consumes signed axes independently of physical keys. The desktop collect example adapts WASD into this API; editor preview and older hosts can still use the legacy digital Game::step interface. The reflected InputPlugin provides the same typed state through commands. No OS-level input injection or global input hook. See [input.md](input.md).


## Native game audio binding (v0.37)

The optional game audio module connects typed simulation observations to a prepared mixer. Live node coordinates and script events drive exclusive looping emitters and one-shot cues, and reset epochs rearm the bindings. The adapter runs independently of rendering, GUI and devices, with no serialization or allocation in valid sync or mixing. Hardware integration and persistent authoring data remain future work. See [audio.md](audio.md).


## Native animation blending (v0.38)

The animation crate provides a typed two-clip local-space blend with independent clocks and a caller-controlled weight. Missing tracks use authored transforms. The result is a separate validated hierarchical scene, and reflected sampling does not change authoring or playback state. The API is a foundation for transitions, not a skeletal mixer or a frame scheduler. See [animation.md](animation.md).


## Custom mesh shading (v0.39)

The native render crate accepts a bounded, CPU-validated WGSL shading extension. It preserves the built-in vertex transform, explicit camera/material bind group ABI and shadow geometry. GPU compilation prepares direct and HDR variants before publishing the pair; validation failure retains the previous pair. The built-in pair stays resident for immediate reset. Shader compilation is explicit host work, not per-frame work or a remote file command. This is a trusted fragment shading extension, not a sandbox or arbitrary render graph. See [shaders.md](shaders.md).


## Native render graph (v0.40)

The CPU graph compiler validates single-producer logical resource versions, imported inputs, dependency cycles and bounded names/counts. It produces deterministic pass order and logical resource usage intervals. Renderer3d caches the native frame plan by shadow/HDR/bloom configuration, and dispatches actual GPU encoding in that order. Existing textures, bindings and pipelines remain host-owned; logical versions do not allocate physical resources. See [render-graph.md](render-graph.md).


## Engine lifecycle (v0.41)

Application owns a sealed Engine and drives optional native plugin lifecycle hooks. Start follows dependency-safe registration order, each fixed tick runs Input then Fixed, Frame runs once per host frame (even paused), and Stop cleans attempted starts in reverse order. Raw Engine users retain manual command execution; lifecycle hooks only run in Application. RuntimePlugin and InputPlugin register real typed fixed/input callbacks, sharing the same native 60 Hz interval. No automatic GUI, GPU or audio scheduling yet; existing desktop hosts remain separate. See [lifecycle.md](lifecycle.md).

## Native project state (v0.42)

`axiom-project` owns the existing version-1 authoring document, visual state, validation and explicit non-overwriting persistence. Editor APIs re-export the same types; no second copy of the authoritative model or file format is introduced. Its default dependencies use CPU-only render settings, game rules, scene, assets and animation; it requires neither desktop nor audio device, GPU or model. Hosts select paths and asset roots explicitly. The CLI project feature exposes local validation and roundtrip, not remote file access. This is authoring persistence, not a complete runtime checkpoint or packaged game format. See [project.md](project.md).

## Native ECS queries (v0.43)

Native component columns expose allocation-free two-column intersections. A bounded registry traversal resolves two distinct mutable or read/write columns safely; the join iterates the smaller dense column and probes the other by entity ID. Trusted code must preserve value invariants. No storage migration, unsafe code, new dependencies or parallel scheduler. See [runtime-queries.md](runtime-queries.md).

## Native game runtime (v0.44)

The GamePlugin owns one authoritative Game service and advances it in the Fixed phase after InputPlugin sampling. GameRuntime is a convenience host over Application, with explicit controls, pause, reset and shutdown. Its typed game and read-only status command observe the same live simulation used by the desktop Collect/Gate example; no separate World plugin or duplicate desktop accumulator is required. Project::start_game validates asset references and creates the same headless host. Custom hosts can compose GamePlugin with other native plugins. The world clock can reset or stop at victory while application and input clocks continue monotonically. This does not yet schedule animation, GPU or audio through lifecycle callbacks; the desktop host submits render batches from the native Game. See [game.md](game.md).

## Resource lifetime (v0.45)

AssetStore keys include the canonical asset root and manifest path. Explicit reload decodes before replacing the cached Arc under the same ID; unload removes cache ownership and never recycles IDs. Renderer3d maintains a bounded map of GPU mesh handles rather than an append-only vector. Hosts may unload nondefault handles or prepare a replacement for an existing handle; invalid or stale draw handles are rejected before encoding. CPU and GPU changes are explicit host operations, not automatic watchers or cross-device transactions. The frame path still reuses instance buffers. See [assets.md](assets.md).

## Native game audio output (v0.46)

GameAudio and DeviceGameAudio share binding preparation and commit logic. The optional device adapter moves the prepared mixer into CPAL's callback and sends bounded fixed-size packets from the host; no second PCM mixer or per-frame serialization. A queue rejection does not consume rule events or advance binding state. Device callback errors are observable; automatic reconnection is not implemented. See [audio.md](audio.md).

## Native game extensions (v0.47)

World::register_systems compiles a bounded batch of explicit before/after constraints before publishing the native execution order. Built-in movement remains first. Missing dependencies, cycles and invalid names fail without changing the existing schedule. Sequential frame execution remains a simple iteration of function pointers. Game::with_setup and GameRuntime::with_setup expose additive typed component and native system setup against the actual game world before its reset checkpoint. Plugins use authored node IDs to bind their data; no duplicate game world or editor dependency. Custom systems are trusted Rust code, not isolated or parallel. See [game.md](game.md).

## Runtime transform animation (v0.48)

A compiled RuntimePose owns the fixed authored hierarchy and two reusable matrix buffers. GameSetup may install it before play; Project::start_game passes the authored clip into the same native runtime. Fixed game ticks advance its clock, while render objects, non-body node positions and rule proximity use the published matrices. Physics remains authoritative for bodies; animated body ancestry is rejected. This is native object animation, not skeletal skinning or an animator UI.

## Native render extensions (v0.49)

Trusted hosts may register bounded native color pass callbacks at SceneColor or SurfaceColor. FramePlan compiles logical color versions and dispatch indices; Renderer3d executes the registered encoder at the compiled stage with actual attachment format and viewport. Removal recompiles the plan. This is a practical extension boundary, not a fully general physical resource graph. The original host overlay remains available. See [render-graph.md](render-graph.md).

## Physics collision layers (v0.50)

The authoritative Body3d collider carries membership and response masks, used consistently by discrete contact and CCD. Native and reflected spatial queries independently select membership bits. Game body definitions persist the same filter with compatible JSON defaults. Query-only colliders use a zero response mask; no separate sensor solver or event pipeline is introduced.

## Standalone project player (v0.51)

The optional axiom-game desktop module owns the existing winit window and Renderer3d around a supplied GameRuntime. Collect and axiom-project's standalone player use this same host. Project maps persisted appearance and camera fields into DesktopSettings; default project construction uses decoded manifest materials. No editor dependency is introduced. Device audio is still a separate optional host adapter. See [project.md](project.md).

## Native input edges (v0.52)

Staged action threshold edges are latched across fixed-step boundaries without a per-event allocation, then consumed exactly once by the sampled InputState. Reset clears stale input edges. The optional desktop game host maps physical keyboard and mouse buttons to native action slots through validated DesktopControls; the headless runtime is unchanged.

## Native mesh skinning (v0.54)

SkinPlayer uses a fixed native rig, clip and four-influence weights to deform a mesh in CPU model space. The optional desktop host binds a skin to a renderer asset batch, samples by authoritative game tick, and updates the existing vertex buffer and culling bounds. No editor or model dependency; per-instance/GPU skinning and glTF skin import are not yet implemented.

## Sampled contact transitions (v0.55)

Native ContactTracker observes bounded touching pairs and deterministic Begin/Stay/End transitions after physics and game rule execution. It is an opt-in GameSetup capability, not a change to the impulse solver. Reset clears the observation state; no per-frame JSON or required device dependencies.

## Native world persistence (v0.57)

World state export/import is explicit control-plane I/O. The versioned JSON contains entity and component dense order, tick, ID high-water mark, schema descriptors and native system names. Restore uses the receiving host's existing typed storage constructors, validators and function pointers, publishing only a completely validated candidate. No executable code or dynamic registration is loaded. Existing world checkpoints and cached handles must be treated as invalid after successful replacement. See [world-state.md](world-state.md).

## Game session persistence (v0.58)

The native host validates saved ECS, rule progression and pose against the same authored definition, then publishes them together while retaining its original reset checkpoint. Input debt is cleared; contact and audio adapters rebase at the game discontinuity epoch. This is a fixed-topology game session contract, not arbitrary plugin service persistence.

## Desktop gamepad adapter (v0.59)

The optional gilrs adapter runs only at the desktop host boundary, stages normalized controls into existing InputState and leaves the fixed game lifecycle unchanged. The host selects one connected controller and validates exclusive slot mappings; device initialization is explicit. No physical input backend is required by headless builds.

## Native glTF skin import (v0.60)

Optional native source import preserves indexed geometry, source joint weights and inverse binds, compiling a selected supported glTF animation into the existing typed clip and pose pipeline. Desktop host replacement is explicit and preserves authored gameplay transforms and colliders. No editor or model dependency. Import restrictions are documented in animation.md.

## Native distance joints (v0.61)

Optional distance constraints are typed ECS data; the existing physics system resolves live endpoint IDs and projects center-distance and radial velocity alongside the contact iterations. No replacement physics runtime or required dependency. GameSetup exposes authored-node attachment; checkpoints and session state use the same component contract.

## Oriented box physics (v0.62)

Opt-in box angular state extends the existing native solver to oriented broadphase/narrowphase and world-space tensor response. The same orientation is used for queries, static-box sphere CCD, sampled contacts and optional game render transforms. Legacy AABB behavior remains the default. Single-point contact approximation and missing manifold/continuous dynamic-body support are documented limits.

## Native gameplay role (v0.63)

A native rules mode runs without a required player or demo objective. The trusted host selects one versioned NativeLogic role, with typed callbacks around simulation, and can compose additional lifecycle plugins before sealing. State lives in the same ECS; existing save/reset and render extraction apply. No external runtime or JSON dispatch in callbacks.

## Runtime objects (v0.64)

Native game hooks may spawn and despawn bounded independent entities with typed visuals, optional physics and custom components. The same renderer extraction and ECS persistence handle these objects; the host declares asset paths before GPU loading. Authored nodes and runtime entity IDs remain separate. No runtime asset I/O or scene-file mutation.

## Native plugin contracts (v0.65)

Composition selects trusted static Rust providers by stable role name and exact contract revision before creating a fresh Engine. Provider identity is distinct from the role namespace; required roles and versioned dependencies are preflighted in deterministic order. A compatible user provider can replace a default before Application sealing. Existing typed services, staged registration and lifecycle contracts remain authoritative. See [plugin-contracts.md](plugin-contracts.md) and [core-closeout.md](core-closeout.md). Tool-specific contracts and editor plugin manager are not implemented.

## First authoring system role (v0.71)

The new default axiom-editor composes the required project_session and ui roles using the existing native Composition. The project service owns one validated Project and explicit asset root; compatible UI providers register the same UiDriver and own the window/event loop. The authoring Application owns start/advance/shutdown. The default SystemUi uses egui/winit and the shared lightweight WindowSurface without 3D scene allocation. The legacy validation host is axiom-editor-legacy. No shipping game dependencies on editor/UI. See [system-ui.md](system-ui.md). Physical core acceptance is still open; authoring started at the maintainer's explicit direction.

## Authoring plugin inventory (v0.72)

The authoring host exposes typed PluginSettings containing selected required roles and explicitly supplied optional native providers. UI is a consumer, not an independent registry. Required roles stay enabled regardless of implementation identity. Optional provider selection persists at the host boundary, is dependency-validated and applied by fresh Composition on relaunch; no live service removal or plugin package loading. Shipping dependencies are unchanged.

The v0.72.1 UI provider owns separate native main and settings windows in one event loop, with independent window surfaces and egui input/render state. Both use the same authoring services; settings content uses the full client area rather than an embedded fixed-height dialog.

## Scene View (v0.73)

The required scene_view revision 1 role registers a SceneDriver factory for a native SceneView. The UI hosts the selected scene renderer in the central client area while Settings uses a separate plain surface. SceneView owns camera/navigation, GPU resources and extraction cache, not project state. The ProjectSession revision invalidates caches after open/add; + Cube commits a validated project candidate. The renderer reuses Renderer3d and its overlay boundary. Asset loading and ordinary initialization errors have local diagnostics; a failed scene factory falls back to the plain UI. Static providers still share a process and compiler, so a panic, compile error or required-role composition failure is not isolated. No hierarchy/inspector, dynamic loader or runtime plugin hot reload.

## Hierarchy (v0.74)

The hierarchy revision 1 role registers a HierarchyDriver factory. Its panel reads the authoritative ProjectSession, caches a validated Scene by document revision and uses the existing parent-first hierarchy_rows helper. Fold state belongs to the view, while single-object selection belongs to ProjectSession; unknown node IDs are rejected and opening a different project clears selection and fold state. Scene View consumes the same selection and uses existing mesh-local bounds picking to select nodes and draw an editor-only bounds outline. The host can replace system providers by stable role via build_with_authoring_plugins; older build entry points remain available. No game/runtime dependencies are added.

## Object creation catalog (v0.75)

Scene and Hierarchy both enqueue one typed AddRequest in ProjectSession via a common context menu. The native UI owns the independent catalog window. An AddRequest captures the document generation and optional parent, rejecting stale project/parent references. Object creation validates a complete candidate before publishing, updates selection and invalidates revision caches. Native built-in meshes use the reserved __axiom_builtin__/ namespace through AssetStore (no project-local file writes). Project.empty_nodes is an optional backward-compatible field: explicit non-mesh nodes are skipped by the default Scene View, while old snapshots keep their legacy proxy rendering. The legacy editor rejects explicit empty-node snapshots rather than silently dropping the metadata. Canvas is a visible but unavailable category; screen-space UI runtime is not implemented.

## Inspector and Project Explorer (v0.76)

Independent required inspector and explorer revision 1 roles register their own panel factories. The UI host places the inspector on the right and resource explorer on the bottom before the central Scene View. ProjectSession owns mutually exclusive node/file selection, validates edits through Project::validated_scene, and publishes successful changes with a new revision. Inspector presents local transform angles in degrees and uniform scale. Explorer builds a bounded root-confined snapshot (no symlink/junction traversal, max 4096 entries and depth 16), with explicit F5 refresh while hovered. Selection stores file metadata only; no file execution, decoding or modification. Both roles are replaceable using the existing system selection contract. No new dependencies or shipping UI dependencies.

## Builder and in-viewport Runtime (v0.77)

The required builder revision 1 role registers a typed BuilderDriver. Its start callback captures ProjectSession's current Project and asset root; a local worker validates and stages referenced resources, compiles the generic axiom-player using a fixed trusted engine workspace command (locked/offline), then checks the packaged executable outside the source root. The UI polls the job result and never executes project-provided commands. The package owns its snapshot and resources, not the editor. The default SceneView owns an independent GameRuntime preview, extracts actual runtime render objects into existing GPU batches, uses the saved game camera and focused WASD input, and discards the preview on stop or authoring revision change. Both paths use Project::start_portable_game (serialized rules v1/v2 only). Projects without rules or custom native v3 logic are explicitly rejected rather than silently substituted. No new dependencies.

## Dockable workspace (v0.78)

System UI owns one editor-local DockState keyed by tool role, not project data. Hierarchy, Inspector and Explorer revision 2 views render into a host-provided egui::Ui; they still use the same ProjectSession and remain independently replaceable. Docking moves the presentation slots, never provider instances or authoritative project state. The Scene view uses the existing renderer and a transparent dock body, remains on the main GPU surface, and exposes a default hidden hook for tab visibility. No shipping runtime dependency, scene serialization or project format changes.

The v0.78.1 UI host promotes detached tool tabs into native winit windows with independent egui contexts and GPU surfaces. A single provider instance is rendered by either the main workspace or its native tool window, never both. The host routes input, repaint deadlines and authoring selection changes across all windows. Closing a tool window returns its tab to the main dock.

The v0.79 explorer implementation separates resource indexing, navigation/presentation and bounded asynchronous thumbnail decoding. Navigation and visual state are local to the replaceable editor tool; file selection and scene opening still go through ProjectSession. Folder creation and reveal validate canonical root-confined paths, with no overwrite or arbitrary file launch. The existing image crate is an optional desktop-only editor dependency; no runtime or core changes.

The v0.80 required camera revision-1 role registers CameraDriver for the camera component in Inspector. Project owns optional validated CameraRig metadata keyed by existing scene node IDs; the role never duplicates camera state. World transforms resolve the existing Camera3d type. Scene View and the desktop player use the same project camera resolution. Deletion is a queued ProjectSession transaction shared by both authoring surfaces and validates a complete candidate before publication. No core or ECS API changes.

The v0.80.1 portable project startup accepts absent Game Rules by using the existing native no-objective rules mode only for the runtime instance. No implicit gameplay, physics bodies or serialized rules are introduced. A bounded trusted setup opt-in preserves legacy unmeshed proxy nodes without bodies while leaving explicit empty nodes invisible; compatibility metadata is included in runtime session definitions only when proxies are enabled. Play, Builder staging and standalone player all reuse Project::start_portable_game. Existing explicit native v3 linkage policy is unchanged.

The v0.80.2 cascade deletion transaction is implemented in axiom-project (Project::stage_delete), reusable without UI or GPU. ProjectSession binds staged candidates to the source revision and publishes only a validated candidate after required gameplay confirmation. Rules v4 is a portable data-only physics mode with no required player, script or pickups, reusing native simulation; explicit v3 native-code linkage remains distinct. This permits deleting a required gameplay object without dropping unrelated physics or silently substituting native code.

The v0.81 colliders revision-1 role registers ColliderDriver with Inspector and Scene View presentation hooks. Project::stage_collider edits the existing Rules.bodies records transactionally; rule-free projects acquire portable physics-only rules v4 when a collider is added. No duplicate serialized collider map or editor-only simulation. The same BodySpec supplies rendering wireframes and runtime physics. ProjectSession validates before publishing and guards removal by source generation/revision. Default body geometry is world-space centered AABB or sphere; editor meshes and scene transform remain separate from world-space collider dimensions. The role and its UI are not linked into shipping players.

The v0.82 Scripts role registers ScriptDriver for Inspector and script-file editing; shipping behavior lives in axiom-game::behaviors, not editor code. Rhai 1.23.4 is pinned with no external module/time features, bounded compilation/evaluation, no OS APIs and explicit scalar component/shared state. Project stores optional relative .rhai references; startup resolves and compiles source under the asset root. The existing game runtime executes start/update before physics, with live body position/velocity and visual pose; session reset clears script state. No new rule interpreter in the editor. Legacy v1/v2/v3 rules remain readable; conversion and the new scripted sample use v4 purely as the existing serialized physics container. No new engine-core coupling.

In v0.82.1 Inspector owns the single component-add menu and layout. The Colliders and Scripts role contracts advance to revision 2 to expose explicit add_menu presentation hooks alongside inspect; custom static providers must implement this revised contract. The hooks use ProjectSession transactions and cannot replace an existing component through add actions. No runtime changes, dependencies or project format changes.

The v0.83 materials role exposes MaterialDriver for the automatic mesh Inspector section. Project owns an optional mesh-independent MaterialLibrary; authoring mutations validate named assignments and real assets transactionally. axiom-assets resolves independent texture sets without changing geometry. The renderer retains the legacy mesh/material path and adds optional linear metallic/roughness texture bindings (white defaults) and per-batch validated custom fragment pipelines. The shader ABI now has twelve resource bindings; existing custom_shade helpers remain callable. Editor and player resolve the same definitions, and the Builder includes their dependencies. Rendering batches remain limited to the existing 16 non-default handles; no engine-core changes. Native skin overrides and named surface variants on the same asset are not supported together in this increment.
