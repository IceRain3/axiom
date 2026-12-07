# Architecture

## Goal

Axiom is a native Rust game engine whose capabilities are discoverable and extensible by external agents. The engine is not an LLM-powered gameplay system. It must remain useful without a model or network connection.

## Foundation

- `axiom-core`: plugin composition, typed services, command metadata and execution.
- `axiom`: public facade and default capabilities.
- `axiom-cli`: JSON-capable local command interface.

The engine core depends on neither the CLI nor an agent harness. Service registration is staged before commit; a failed registration does not modify the registry. This is not a general transaction system: command execution can mutate state and is not automatically rolled back.

## Future architecture

The control plane handles model sessions, discovery, permissions, observations and commands. The data plane runs simulation, rendering, physics and gameplay. Commands cross this boundary at explicit safe points. External calls must not block a frame.

Runtime hot paths use native typed data and do not require JSON, reflection or dynamic agent calls. Reflection and command schemas describe selected interfaces, not arbitrary memory. Native plugins are trusted code. Untrusted extensions need a separate sandbox, capability checks and resource limits.

Static Rust plugins are the initial extension mechanism. Dynamic ABI and hot reload are separate future specifications. The planned harness is optional and model-independent.

## First vertical slice

1. Compose plugins and discover their commands.
2. Run a small headless world with explicit simulation steps.
3. Observe state and apply validated mutations.
4. Connect an external agent through a persistent local session.
5. Demonstrate a complete inspect, modify, execute and verify loop.

## Current limitations

No persistent server, automatic schema validation, permissions, engine scheduler, graphics, dynamic loading or LLM integration yet. Command handlers validate their own inputs. The CLI starts a new process for each call. Plugin registration checks dependencies already loaded; it does not resolve them automatically.
