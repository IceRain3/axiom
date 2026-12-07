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
