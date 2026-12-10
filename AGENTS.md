# Agent instructions

Axiom is an agent-native game engine written in Rust. AI is an external development capability, not a required gameplay mechanic.

- Read `docs/architecture.md` before making architectural changes.
- Keep the engine core independent of the harness, CLI, renderer and specific LLM providers.
- Prefer small, composable modules and explicit contracts.
- Do not introduce model calls or JSON serialization into frame-critical systems.
- Treat external inputs as untrusted; do not expose unrestricted shell or native execution through an agent API.
- Preserve existing public APIs where feasible; document intentional changes.
- Add tests for behavior and failure paths. Run `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace`.
- Do not report unrun checks as successful.
- Do not commit credentials or model API keys.

## Authoring direction

Build reusable engine primitives and discoverable extension seams rather than hardcoding one game's visual style or rules. Make authoring state inspectable and editable by external tools using the same authoritative values as the editor. Keep arbitrary Rust/WGSL source changes in a host-controlled build/test workflow, separate from runtime data commands. Do not require a particular LLM, provider or network service.

## Core-first development policy

Complete and verify the native engine foundation before expanding the authoring application into a full tool suite. The current desktop editor is a validation host, not the final architecture. Keep runtime/authoring capabilities reusable without GUI or LLM dependencies. After the core readiness review, agree on the next task plan with the maintainer. The authoring host ships with default **system plugins** for its essential tool roles (viewport, inspector, explorer, animator, code editor and other agreed tools). A role required by a host must have a compatible implementation, but the default implementation is replaceable by a user plugin implementing the same contract. Optional extensions may be enabled or disabled independently. Tools consume the same authoritative native engine services; do not duplicate runtime subsystems in tool plugins. Headless/shipping builds do not need editor plugins. Native static role composition is specified in docs/plugin-contracts.md. Editor tools are sandboxed WASM plugins in `plugins/` implementing the role contracts in `contracts/` (docs/wasm-plugins.md); only plugins that need native access (ui, scene_view, project_session, builder, agent) stay compiled in. Do not extend the core scope just to reach feature parity with other engines.

## Git workflow

Maintain only the persistent `main` branch. The maintainer explicitly requests direct publication of authoring plugin increments to main. Do not create additional branches or force push. CI remains enabled and failures must be reported and repaired. Native static Rust plugins are not process-isolated; direct publication is not proof of safe loading. Prefer a working end-to-end game runtime over version-count targets or speculative feature expansion.

The maintainer explicitly authorized the first authoring system plugin before physical core acceptance was recorded. Keep the v0.70 hardware gate open; do not claim it passed. v0.71 is the System UI preview. The legacy validation host was removed at the maintainer's request; `axiom-editor --control-stdio` is the live agent bridge. Implement only the agreed UI/menu scope; additional tools require their own contracts.
