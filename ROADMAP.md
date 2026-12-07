# Roadmap

Milestones are goals, not release dates.

## Foundation
- [x] Cargo workspace and public engine facade
- [x] Static plugin registration and dependency checks
- [x] Typed service registry
- [x] Discoverable JSON command descriptors and local CLI
- [ ] Verify CI, lock dependencies and establish reproducible builds

## Headless engine (current)
- [x] Fixed-layout world and deterministic test scenarios
- [x] Explicit simulation steps and bounded entity inspection
- [x] Commands for discovering and mutating built-in components
- [ ] General ECS and extensible component reflection
- [ ] State snapshots, rollback and scheduler
- [ ] Baseline CPU and memory benchmarks

## Agent harness
- [x] Persistent stdio JSON Lines session and structured errors
- [ ] Multi-session transport and lifecycle
- [ ] Capability permissions and safe command boundaries
- [ ] Pluggable model adapters and context assembly
- [ ] Agent-driven test and verification loop

## Graphics and beyond
- [ ] Minimal renderer and input
- [ ] Render graph, assets and physics
- [ ] Agent-accessible debugging and profiling
- [ ] Editor, plugin ecosystem and optional dynamic extension loading
