# Roadmap

Milestones are goals, not release dates.

## Foundation (current)
- [x] Cargo workspace and public engine facade
- [x] Static plugin registration and dependency checks
- [x] Typed service registry
- [x] Discoverable JSON command descriptors and local CLI
- [ ] Verify CI, lock dependencies and establish reproducible builds

## Headless engine
- [ ] ECS and deterministic test scenarios
- [ ] Explicit simulation steps and state snapshots
- [ ] Commands for inspecting and mutating a world
- [ ] Baseline CPU and memory benchmarks

## Agent harness
- [ ] Persistent local transport, sessions and structured errors
- [ ] Capability permissions and safe command boundaries
- [ ] Pluggable model adapters and context assembly
- [ ] Agent-driven test and verification loop

## Graphics and beyond
- [ ] Minimal renderer and input
- [ ] Render graph, assets and physics
- [ ] Agent-accessible debugging and profiling
- [ ] Editor, plugin ecosystem and optional dynamic extension loading
