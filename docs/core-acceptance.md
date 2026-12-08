# Core Ready acceptance (v0.70 gate)

This is the final core closeout checklist, not a release certification. The v0.69 foundation is the core candidate. The maintainer subsequently authorized the v0.71 authoring preview before hardware acceptance; this does not certify Core Ready. See [core-closeout.md](core-closeout.md). Only promote the verified commit; no new feature packages or editor work before acceptance.

## Automated gates

- [ ] Exact candidate SHA has successful CI on Windows, Linux and macOS: format, Clippy default/all features, tests, release build, examples and desktop build.
- [ ] Gate and Native Arena complete, including reset/replay, and core_bench emits actual workload distributions.
- [ ] Locked dependency graph and pinned Rust toolchain resolve without lock changes; package dependency audit rejects editor/harness/network clients, and headless excludes devices.
- [ ] Headless and desktop-enabled native arena release packages both pass outside the source checkout; platform artifacts exist.

Evidence for earlier commits is recorded in performance.md. It is not a substitute for the exact final candidate run.

## Physical acceptance (Windows contributor hardware)

Record commit SHA, OS, CPU, GPU, driver, Rust version, screen resolution and presentation mode. Run from the repository root on the verified candidate. Mark each case PASS, FAIL or UNAVAILABLE; do not infer a pass from compilation. A failed applicable case blocks readiness. Unavailable platforms/devices remain explicitly unverified.

```powershell
git rev-parse HEAD
rustc --version
cargo run --locked -p axiom-project --release --example core_bench
cargo run --locked -p axiom-project --features verification --release --example verify_core
cargo run --locked -p axiom-project --features desktop --release --example native_arena -- --desktop
```

- Native Arena: fire by left click; target hit raises score, projectile disappears; repeat, press R, check score reset, then fire again. Resize, minimize/restore, exit cleanly. Also try the packaged executable with explicit paths outside the checkout.
- Gate: run the following separately. Complete with WASD, test Space pause and R reset, verify sound cues and visible mesh deformation. Import the original skinned glTF fixture, verify deformation and reset, then test physical controller stick movement, focus loss and disconnect/reconnect if available.

```powershell
cargo run --locked -p axiom-project --features desktop-audio --release --example play_project -- --audio-skin
cargo run --locked -p axiom-project --features desktop-gltf-skin --release --example play_project -- --gltf-skin assets/gltf/skin.gltf 2 0
cargo run --locked -p axiom-project --features desktop-gamepad --release --example play_project -- --gamepad
```

- Renderer: verify scene renders with lighting/shadows, normal mapping, HDR/bloom, and native render extension marker (F7 toggle), resize and restore. Test the stress viewer at 1k/10k/100k instances (1/2/3), fixed camera (Home), culling on/off (C), and presentation preference (V). Record actual present mode and several warmed-up intervals. Do not equate delayed opaque GPU pass samples with whole-frame GPU times.

```powershell
cargo run --locked -p axiom-render --features gpu --release --example scene3d
cargo run --locked -p axiom-render --features gpu --release --example stress3d
```

For memory, record process working set/peak on the host and dedicated/shared GPU memory from the OS or GPU profiler during a named workload. The logical CPU/GPU payload counters exclude allocator and driver overhead. Exact allocation counts and full GPU-frame distribution require additional profiler instrumentation; if unavailable, record that limitation rather than fabricate data. Compare repeated runs of the same workload/settings. No arbitrary FPS target is implied for every game.

## Scope of readiness

Supported foundation: trusted static native plugins and exact role revisions, typed services/components, fixed lifecycle, native project and standalone game execution, live object creation, bounded physics/contacts/queries, CPU skeletal deformation and selected glTF import, optional device adapters, versioned data saves, resource validation and render extension boundaries.

Explicit limits: no dynamic ABI, runtime plugin hot reload, general sandbox, automatic arbitrary plugin state persistence, full production rigid-body solver, unrestricted glTF, GPU palette skinning, parallel ECS, streaming or full per-material render graph. The present editor is a validation host, not the new System Plugins architecture. Tool-specific interfaces and plugin manager are next-phase work. Core Ready is readiness to build those tools, not a claim of production-complete features.

Only after recording successful applicable gates and any unavailable evidence, review the result with the maintainer and mark the core accepted. The v0.71 authoring preview was explicitly authorized without claiming this gate passed. Do not add a new subsystem to fill a version number.
