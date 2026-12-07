# Axiom

**The Agent-Native Game Engine.**

Fast by design. Composable by nature. Built for humans and AI agents.

Axiom is an experimental open-source Rust game engine designed to be inspected, controlled and extended by external AI agents. Inspired by the composable architecture of DeepSeek Harness, it treats engine capabilities as discoverable services rather than a fixed collection of AI tools.

AI is a development interface, not a gameplay requirement.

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

The CLI prints JSON; its current calls start a fresh engine each time. Persistent sessions, simulation, model adapters and live engine control are not yet implemented.

## Development status

**Pre-alpha / foundation.** The current code provides a plugin registry, typed services, command discovery and invocation. Rendering, ECS, physics, the agent harness and editor are planned.

Read the [architecture](docs/architecture.md), [roadmap](ROADMAP.md) and [contributing guide](CONTRIBUTING.md).

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
