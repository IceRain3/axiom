# Game framework (v0.11)

Run the first playable game:

```sh
cargo run -p axiom-game --features desktop --release --example collect
```

WASD moves a blue cube in world X/Z coordinates. Collect the eight textured gems to win; walls and obstacles are static box colliders. Space pauses, R restores the initial checkpoint, and Esc exits. Score and victory appear in the window title. Losing focus clears held movement keys.

## Data

The example uses assets/scenes/collect.json (a normal version-1 Scene document) and assets/games/collect.json (version-1 game rules). Body specs reference leaf node IDs and define world-axis half extents and whether each body is dynamic. The player must have a dynamic body. Pickup IDs reference unique leaf nodes without bodies. Rules and scene files are validated before creating the runtime world. The scene can be opened in the existing editor, but the prototype's collider extents are set separately in rules; the editor does not visualize or edit those extents yet.

To use another compatible scene and rules:

```sh
cargo run -p axiom-game --features desktop --release --example collect -- assets my-scene.json my-rules.json
```

The game creates a runtime entity for each scene node and keeps a mapping from authoring IDs to entity IDs. Physical bodies start at resolved world positions. Dynamic objects must be leaves: moving parent/child physics hierarchies are not supported. The game state does not rewrite scene files. A body without a mesh asset renders as a cube sized to its collider. A body with an asset uses the authoring mesh transform with runtime translation. Non-body nodes with assets retain their authored world matrices. Pickup detection uses a 1-unit sphere distance; no physics sensor system yet.

## Native API

Game::new(&scene, &rules), step(Input), player_position, score, target, won, reset, render_objects and read-only world access. Inputs are normalized for diagonal motion. The example schedules fixed 60 Hz simulation ticks with bounded catch-up. Checkpoint reset restores all entities, pickups, positions and ticks, independently of authoring state. The headless crate has no GPU, window, editor or model dependency; desktop is optional. No new external dependency families.

## Limitations

This milestone provides a narrow playable collection game and reusable scene-to-world binding, not a finished generic game framework. No audio, jump, scripting, level transitions, game save files, editor Play/Stop, rotated physics or continuous collision detection. Static and dynamic box colliders use the existing solver. Asset bundles are loaded at startup, and there is no live scene reload. GPU behavior requires manual verification.

## v0.24 update

Version-1 Collect remains supported. Version-2 rules use typed one-shot conditions and actions rather than hardcoded pickup victory. See [scripting.md](scripting.md).

## v0.25 update

Body specs accept optional shape (box by default or sphere with three equal half_extents). For sphere visuals assign a sphere mesh of matching authored radius. Meshless bodies still display box proxies. See [physics.md](physics.md).


## v0.34 native verification API

`axiom_game::probe::run(&scene, &rules, &segments)` returns a typed Report containing tick, player position, score, target, victory, rule events and removed node IDs. The probe creates a temporary Game, never mutates its inputs, stops on victory and enforces the same 120-tick / 16-segment / 64-body / 512-node budget as v0.33. The editor delegates to this API and preserves its existing revision guards and JSON response. A reflected GameProbePlugin depends only on ScenePlugin and accepts supplied rules and input segments; it requires neither GPU, editor nor LLM. The CLI optional game feature includes scene support. For a trusted host file-based check:

```powershell
cargo run -p axiom-cli --features game --release -- game probe assets/scenes/gate.json assets/games/gate.json '[{"ticks":120,"right":true}]'
```

The gate fixture should return tick 83, score 2, won true, removed_nodes [7,8]. The persistent CLI also exposes game.probe after scene.replace. GameProbePlugin does not store a live game instance or rule definition; callers supply rules. Schemas describe structural constraints, while native validation checks cross-references and total budgets. No new external dependencies. No final system-plugin manager or authoring tool suite is introduced in this milestone.


In v0.35, pass `-` instead of inline segments JSON to read bounded JSON from stdin (up to 65536 bytes). This avoids shell argument quoting:

```powershell
'[{"ticks":120,"right":true}]' | cargo run -p axiom-cli --features game --release -- game probe assets/scenes/gate.json assets/games/gate.json -
```
