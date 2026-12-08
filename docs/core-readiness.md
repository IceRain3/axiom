# Core readiness review (v0.41 baseline)

Reviewed main at `df5e33c2f4bd1e552c1fa8b2a4c429fe3fb5bacf`. The [three-platform CI run](https://github.com/IceRain3/axiom/actions/runs/48046085063) passed formatting, Clippy, default and all-feature tests, default release builds, all-feature examples and desktop builds. Windows logs report 152 default and 180 all-feature passed tests. No new local hardware or release performance measurement was performed. This is a static review of key source files, dependency manifests and subsystem contracts, not an exhaustive line-by-line audit or a release certification.

| Area | Status | Evidence and remaining work |
| --- | --- | --- |
| Plugin foundation | Implemented / CI verified | Typed services, staged registration, explicit dependencies and read/write commands in axiom-core. Static trusted Rust composition, no dynamic ABI, fine-grained policy or automatic schema enforcement. |
| ECS | Basic / optimization needed | Dense entity vector, hash indices, 32 optional typed columns, sequential systems and full-copy checkpoints. Native join/access contracts and benchmark-driven storage and scheduling improvements are needed; do not assume archetypes are faster without measurement. |
| Lifecycle | Partial / integration needed | Application drives bounded fixed input/world ticks, ordered hooks, pause and reverse shutdown. Existing game/editor/renderer hosts remain separate; callback failures are not atomic and manual step/rollback can diverge from the clock. |
| Rendering | Partial / hardware verification | Instancing, PBR, local lights, directional shadows, HDR, bloom, procedural IBL and frustum culling. Opaque-only material path, limited asset capacity and missing full graphics profiling. |
| Render graph / shaders | Basic / implementation needed | Graph compilation, lifetimes and built-in GPU dispatch; fixed WGSL fragment ABI and transactional pipeline pair replacement. No custom pass registry, resource descriptors, allocation or hazard model, or per-material shader variants. |
| Assets / GPU resources | Basic / optimization needed | Root-confined bounded AssetStore, canonical cache, persistent GPU uploads, static OBJ/glTF. No unload/eviction, async streaming, full glTF or skin data; 16-bundle cap, no mipmap pipeline. |
| Physics | Basic / optimization needed | AABB and sphere contacts, sphere rotation, restricted sphere CCD, queries. No general rotated rigid bodies, joints or sleeping; scratch allocation and worst-case quadratic broadphase. Evaluate a native Rust backend versus extending the solver with measured workloads. |
| Animation | Partial / integration needed | Transform tracks, native sample and two-clip blending. No skeletal import/skinning, state-machine transitions or runtime animation schedule; scene cloning and validation is not a scalable per-frame pose buffer. |
| Audio | Partial / integration and hardware verification | Native bounded mixer and separate optional CPAL output; GameAudio owns its own mixer, not the output adapter. Need one authoritative playback state, device recovery and audible live game verification. |
| Input | Partial / integration and hardware verification | Native sampled action map and keyboard example. Device discovery, controller/mouse backend, transient events and durable mapping absent. |
| Persistence | Partial / implementation needed | Versioned authoring data in editor desktop feature, separate world checkpoints. Move the reusable project model to a native crate first; then add asset/resource and runtime/plugin state contracts. |
| Gameplay / scene | Basic / integration needed | Scene hierarchy and transactional edits, Collect/Gate playable slices and headless probes. Authoring nodes, runtime World, Game and renderer use distinct state models; no generic unified game host. |
| Diagnostics / performance | Basic / optimization and hardware verification | Render timings, opaque GPU timestamps, isolated CPU/physics/culling examples and prior Windows baseline. No integrated release frame distribution, memory trace or full workload regression gates. |

## Ordered completion plan

1. v0.42: native project state and headless validation, retaining editor compatibility.
2. Runtime/ECS: measured baselines, native typed access and joins, explicit system access/order contracts and scheduling; parallelize only where demonstrated beneficial.
3. Integrated native game host: shared lifecycle, state ownership, safe command boundaries and consistent reset/input handling.
4. Resource lifecycle and import: CPU/GPU handles, unloading/reloading, budgets, texture/material coverage; skeleton and animation data.
5. Graphics extensions: custom passes, explicit resources and validated pipeline contracts; modern material/shadow improvements, GPU capture and timings.
6. Physics: general rigid bodies, robust contact events/queries and scaling; preserve typed integration and deterministic test scenarios.
7. Animation, input and audio: skeletal pose/skinning, runtime transitions, physical device adapters, live playback and recovery.
8. Persistence, diagnostics and release hardening: runtime/plugin contracts, repeatable builds, benchmark and hardware acceptance, a small integrated game fixture.

These are dependency-oriented work packages, not guaranteed single-version releases or a commitment to ship editor plugins after a particular number.

## Core exit criteria

A native headless and desktop game host must load the same validated project, drive real input, physics, animation and audio through explicit lifecycle boundaries and render through extensible native graphics. It must build and run without the editor, harness, model or network. A native plugin must add a component, system and discoverable capability without editing the host. Resource limits, failure paths and save/reopen/reset semantics must be documented and tested. CI must cover three platforms and relevant feature combinations; measured release workloads must include CPU/GPU frame-time distribution, allocations and memory, entity/contact/resource scaling and device smoke tests. Define workload-specific budgets from a recorded baseline rather than inventing performance claims. Review these results before moving to default System Plugins with replaceable implementations. Prioritize a coherent working native game runtime and a small end-to-end game fixture; advanced optional features can be deferred where they do not block that foundation.

## v0.56 integrated acceptance package

The project host now accepts an explicit native input map and setup callback before the reset checkpoint. The verify_core fixture saves and reopens the actual Gate project, uses the native Application, custom typed system, body contacts, saved object animation, CPU skinning, native render extraction and headless PCM. It completes and repeats the game after reset, comparing world position, tick, score, native component counter, contact/cue counts and sample/skin hashes in the same process. This demonstrates a coherent vertical slice, not a generic production-ready engine. See performance.md for the CPU timing scope. Physical GPU/audio devices, general rigid-body physics, imported/per-instance skeletal data, broader game types, runtime save-state and controller discovery are not certified by this test.

Native world state persistence (v0.57) now exports and restores ECS data against already registered types and ordered systems. This is a world-data contract, not yet a full game-session save format; application clock, script/audio/animation and plugin-owned state require separate contracts.

## v0.64 independent native gameplay acceptance

The existing GameRuntime now supports playerless native rules, host-selected versioned gameplay hooks, typed sampled input, additional lifecycle plugins, and runtime-spawned visual/physics entities in the actual game world. The native_arena example exercises a different game mechanic (projectiles, hit contacts and native score) with in-flight save/load, reset and continued play; it has optional desktop presentation and an independent headless test. Gate remains the broad subsystem integration fixture. These fixtures are bounded vertical slices, not proofs of all game genres or production solver scalability. Hardware acceptance and workload-specific CPU/GPU/memory budgets remain open.

## Agreed closeout

The maintainer approved the finite v0.65–v0.70 core closeout. See [core-closeout.md](core-closeout.md) for current scope, exit gates and explicit deferrals. This baseline review is historical; later implementation sections supersede its missing-feature notes.

## Current readiness evidence

The v0.65–v0.69 implementation series is complete in scope, pending exact final CI and physical acceptance. See [core-acceptance.md](core-acceptance.md) for the v0.70 gate. No production-complete physics, graphics, dynamic plugin ABI or arbitrary service persistence is claimed. This historical review is not the current release checklist.
