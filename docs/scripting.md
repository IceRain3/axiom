# Declarative game rules (v0.24)

Run the bundled gate scene, no external assets required:

```sh
cargo run -p axiom-game --features desktop --release --example collect -- assets assets/scenes/gate.json assets/games/gate.json
```

Hold D to move along +X, collect the key, remove the blocking gate and reach the green exit. The window title shows score and latest event; R resets the checkpoint and script state, Space pauses, Esc exits. The same rules work in editor Play mode:

```sh
cargo run -p axiom-editor --features desktop --release -- assets assets/scenes/gate.json assets/games/gate.json
```

Version-1 rules and the original Collect demo remain compatible. Version-2 rules require a script and an empty or omitted pickups list. The Rust Program/Rule/Trigger/Action types are deserialized from bounded JSON, validated against scene node IDs, and executed by Game after each fixed physics tick. No external language runtime or arbitrary code evaluation.

Each rule has a unique name, a trigger, optional min_score, and up to 16 ordered actions. Near compares the world-space centers of two existing nodes using a radius (0.05..100); physics bodies use live positions, non-body nodes use authored world positions. AfterTicks becomes true at or after a specified tick (1..216000). Conditions are level-based, one-shot, not enter/exit callbacks. Empty actions are valid observation-only rules. Remove despawns a non-player leaf, including its physics body, and is idempotent. AddScore increments and saturates at target (1..100000). Win explicitly finishes the game; score alone does not win in version 2. Conditions/actions run in declared order, later rules see earlier actions in the same tick, and a winning rule stops further rule evaluation after its actions. No recursive dispatch. Up to 128 rules; each produces at most one structured Event with tick, name, score and won state. Game::events exposes the bounded history to native hosts. Reset restores the world checkpoint and clears rule history, fired flags, score and victory.

Example rule:

```json
{"name":"key_collected","when":{"type":"near","a":1,"b":8,"radius":1},
 "actions":[{"type":"remove","node":8},{"type":"remove","node":7},{"type":"add_score","amount":1}]}
```

This is the initial data-driven scripting foundation, not a general-purpose language. No repeatable triggers, spawn actions, variable expressions, arbitrary callbacks, script authoring UI, reflected script commands, audio or animation actions, or hot reload yet. Rule names are bounded, source scene is unchanged, and the game still requires a dynamic player body. No new dependencies. Tests cover validation, rule order, timers, deleted nodes, full gate progression and reset. Visual interaction requires desktop verification.
