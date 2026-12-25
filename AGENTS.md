# Agent instructions

Axiom is an agent-native game engine written in Rust with a Unity-like editor. AI is an external development capability, not a required gameplay mechanic.

## Rules

- Read `docs/architecture.md` before making architectural changes.
- Keep the engine core independent of the harness, CLI, renderer and specific LLM providers. Do not require a particular LLM, provider or network service.
- Do not introduce model calls or JSON serialization into frame-critical systems.
- Treat external inputs as untrusted; do not expose unrestricted shell or native execution through an agent API.
- Preserve existing public APIs where feasible; document intentional changes.
- Prefer small, composable modules and explicit contracts. Build reusable primitives, not one game's rules or style.
- Everything is a plugin: each editor tool and each entry of Add Component is a WASM plugin of its own in `plugins/`, implementing a contract from `contracts/` (`docs/wasm-plugins.md`). Only what needs native access (ui, scene_view, project_session, builder, agent) stays compiled in.
- Tools use the same engine services as the game; do not duplicate runtime systems in them. Shipped games contain no editor plugins.
- Every text the editor shows exists in Russian and English (`crates/axiom-editor/lang/`).
- The wiki in `wiki/ru` and `wiki/en` has the same pages; change both. Put guides there, and only contracts for contributors in `docs/`.
- A limit either protects from a hang or a broken file, or comes from the device; its error names the limit, the present number and what to do (`docs/architecture.md`).
- Do not commit credentials or model API keys.

## Checks

Add tests for behavior and failure paths. Do not report unrun checks as successful. Run:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
(cd plugins && cargo fmt --all --check && cargo clippy --all-targets -- -D warnings && cargo test)
```

With the plugins built (`cargo run -p axiom-cli -- plugin build-all plugins`), `AXIOM_TEST_PLUGINS=$PWD/plugins cargo test -p axiom-editor --features desktop --lib` tests the real modules; adding `AXIOM_WRITE_WIKI=1` and `-- wiki_` rewrites the generated wiki pages.

`axiom-editor --control-stdio` drives the running editor (`docs/protocol.md`).

## Git workflow

Maintain only the persistent `main` branch. The maintainer explicitly requests direct publication of authoring plugin increments to main. Do not create additional branches or force push. CI remains enabled and failures must be reported and repaired.
