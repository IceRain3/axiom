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

**Pre-alpha / v0.3 ECS foundation.** The runtime adds dense typed component columns, session-local component definitions, component queries, a sequential native system schedule and in-memory checkpoints. The built-in movement storage and v0.2 API remain compatible. Arbitrary runtime schemas, parallel scheduling, rendering, physics, model adapters, permission policies and the editor remain planned.

Try the [component and checkpoint workflow](docs/protocol.md#extend-and-restore-the-world). Run the CPU baseline with:

```sh
cargo run -p axiom-runtime --release --example benchmark
```

This measures only the built-in movement loop, not a complete game or a comparison with other engines.

Read the [architecture](docs/architecture.md), [roadmap](ROADMAP.md) and [contributing guide](CONTRIBUTING.md).

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
