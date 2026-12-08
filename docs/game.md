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

## Shared native game runtime (v0.44)

`axiom_game::runtime::GamePlugin` requires InputPlugin and registers the actual Game service. Install the input map with `move_x` and `move_z` before Application::start. Input sampling occurs in the Input phase; the Game advances in Fixed. No RuntimePlugin is needed for this Game, which owns its own World. Custom native hosts may register additional plugins around this service. The read-only `game_runtime.status` command returns live world tick, reset epoch, player position, score, target and win state. This is separate from the isolated authoring game probe.

`GameRuntime::new(scene, rules, map)` starts a convenience host. `movement_map()` uses slots 0/1 for negative/positive X and 2/3 for negative/positive Z. Stage controls, call advance with elapsed seconds, and consume game().render_objects() from the same authoritative world. Pause and resume use Application's clock. Reset restores the game checkpoint, clears staged controls, discards fractional clock debt and resumes. Input and application ticks remain monotonic; the game world tick resets to zero and stops advancing once won. Call shutdown explicitly. The desktop Collect/Gate example now uses this host rather than a separate simulation accumulator. GPU resources and window callbacks remain desktop-owned.

`axiom_project::Project::start_game(root)` validates real asset references and game rules, then starts this runtime with the default movement map, without a GPU or editor. It is an explicit host operation; it does not yet apply project animation or visual settings to a renderer, or connect audio devices.

```powershell
cargo test -p axiom-game
cargo test -p axiom-project
cargo run -p axiom-game --features desktop --release --example collect -- assets assets/scenes/gate.json assets/games/gate.json
```

Tests verify actual Gate progression through lifecycle, bounded ticks, pause, reset, invalid configuration and starting a project without desktop. Hardware smoke tests remain required.

## Native gameplay extensions (v0.47)

`Game::with_setup` and `GameRuntime::with_setup` accept a setup callback before the reset checkpoint is captured. `GameSetup` registers typed components, inserts data by authored node ID, and installs native systems. It does not expose destructive world operations or allow replacing authored physics bodies during setup. Custom systems use the existing trusted typed Components API and must preserve invariants. Reset restores their initial data and schedule along with physics and script state.

```rust
use axiom_core::Result;
use axiom_game::GameSetup;
use axiom_runtime::{Components, Entity, SystemSpec};
use serde_json::json;

fn update(_: &[Entity], components: &mut Components, _: f64) {
    for health in components.column_mut::<i64>("health").unwrap().values_mut() {
        *health = (*health - 1).max(0);
    }
}

fn configure(setup: &mut GameSetup<'_>, player_node: u32) -> Result<()> {
    setup.register_component("health", json!({"type":"integer"}), |_: &i64| Ok(()))?;
    setup.insert_component(player_node, "health", 100_i64)?;
    setup.register_systems(&[SystemSpec {
        name: "update_health",
        after: &["physics3d"],
        before: &[],
        run: update,
    }])
}
```

A batch may reference any existing system or another declaration in that batch. The compiler rejects unknown names, duplicates and cycles. Movement always runs first; ties follow prior execution order then new declaration order. The compiled schedule is checkpointed. No per-tick sorting, allocations from the scheduler, parallel execution or dynamic native code loading. Direct native systems are trusted; user code may allocate or fail independently. Custom host plugins can use GamePlugin::with_setup before sealing Application.

Tests cover ordering, actual mutations, invalid graph atomicity and restoring custom game state on reset.

## Game session persistence (v0.58)

GameRuntime::encode_session / restore_session and save_session_new / load_session operate at explicit host boundaries. The versioned session carries ECS state, the authored scene/rules/clip/contact configuration, ordered one-shot rule history and animation time. Load requires matching authored definitions and trusted native component/system registrations. Candidate entities, body membership, rule names/order/scores and removals are validated before publication. Proximity history is not replayed or authenticated; this is a local data format, not a tamper-proof competitive save. Native system implementations and arbitrary service state are not serialized. Reset still restores the original authored checkpoint. File saves never overwrite an existing file; a write failure may leave a partial new file.

Loading increments the game discontinuity epoch, rebases sampled contacts without historical transitions, and skips already-fired audio cues while permitting future cues. Mixer voice cursors and device queues are not saved. Runtime load preserves pause state, clears input/clock debt, and keeps application/input IDs monotonic in the current host. Game world tick is restored independently. Desktop skin time is derived from that tick. Session limit is 72 MiB; existing world limits apply. Current fixed authored game topology only; no dynamic object creation, code loading, arbitrary service serialization, save migrations or editor UX. Tests cover continuing after load, deterministic replay, reset, invalid data atomicity and audio cue rebasing.

## Native gameplay (v0.63)

Rules::native or rules version 3 selects an unconstrained scene with no pickups or script. Player 0 means no player; a nonzero dynamic body can serve as an optional listener anchor but is not driven by legacy movement. Native scenes never stop on the demo victory condition and use neutral render tints. GameSetup::set_native_logic installs one trusted NativeLogic implementation (stable ID/version, optional before/after function pointers); a bare native scene can run without one. A custom ActionMap can omit move_x/move_z. GameRuntime samples input once, calls native before logic, advances the actual world and contact sample, then calls after logic. NativeTick exposes typed ECS data, input and previous/current contact observations, not the simulation clock or registry. Store mutable gameplay state in registered components; those values reset and persist. Logic compatibility is checked by explicit ID/version, not by inspecting native machine code. A host should bump versions for incompatible behavior. A native hook error faults the application; there is no automatic tick rollback. Legacy probes run only the bare authored simulation, not host-selected native logic.

GameRuntime::with_plugins and Project::start_game_with_plugins install additional trusted lifecycle plugins after input and game_runtime, before Application sealing. Services::get_pair_mut safely borrows distinct typed services. Fixed hooks of added plugins run after game simulation. Their arbitrary service state is not automatically reset or saved. The existing session format remains compatible for legacy rules; native game sessions include the gameplay role descriptor. Native rendering currently uses fixed authored topology. No dynamic code loading or editor dependency.

## Runtime objects (v0.64)

NativeTick::spawn creates independent runtime entities with RuntimeVisual (asset, transform and tint), optional Body3d and a fresh monotonic ID. The host declares up to 16 assets before play; authored asset references are included, and native Project starts add validated visual material entries. DesktopGame preloads declared assets even when no object uses them yet. No asset decoding or file access during spawn. No asset selects the built-in cube; body pose/primitive extents override visual placement where applicable. NativeTick::set_visual updates a live runtime object, insert_component attaches custom typed state, and despawn removes only runtime objects. Capacity is 4096 runtime objects and 256 total bodies. Authored scene topology is not mutated. RenderObject now exposes a runtime entity ID; node is zero for spawned objects. Runtime visuals and bodies use the same ECS save/checkpoint path; session load checks allowed assets, authored membership and budgets. Reset removes spawned objects and IDs are not recycled. Low-level native components remain trusted; use the validated APIs to preserve invariants. No runtime hierarchy, prefab packages, dynamic emitters or per-instance skin playback yet.

The native_arena example is a second playable slice independent of Gate/Collect. Its native callbacks spawn a projectile from a custom fire action, consume contact events, update a typed score and despawn the projectile. It verifies an in-flight session save/load, subsequent hits and reset. The desktop host optionally uses Presentation callbacks for camera and title; the example uses the left mouse button to fire. The headless release example also runs in CI.

## Runtime hardening (v0.66)

Session export now checks the same world membership, runtime visual asset and body invariants as import, in addition to typed ECS serialization checks. Trusted low-level native mutations can violate cross-component contracts; an invalid state is refused at save rather than producing an unreadable session. Input staging through GameRuntime rejects calls after stop/fault. Native code still owns its typed data invariants during ticks, and failures are not automatic simulation rollback.

## Standalone native game package (v0.69)

Native Arena version 2 uses a decoded projectile asset and a native ArenaStatus plugin to expose the authoritative score without maintaining a second state. The same executable accepts --assets, --project and --write-project. Native code remains compiled into the game, not selected or executed from JSON. A minimal portable package contains only the executable, project and three asset files. The source-tree fallback is for development; packages pass explicit paths. See [standalone-game.md](standalone-game.md).
