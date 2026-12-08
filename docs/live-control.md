# Live visual control (v0.30)

The desktop editor can be launched as a trusted local child process with `--control-stdio` (after scene arguments). The same window is controlled by its human UI and the external JSONL client. The existing headless CLI remains unchanged. There is no model connection.

PowerShell demonstration:

```powershell
@'
{"id":1,"method":"observe","command":"live.visual","input":{}}
{"id":2,"method":"call","command":"live.patch_visual","input":{"materials":{"materials/pbr-0-0.json":{"tint":[0.05,0.3,1,1],"pbr":{"metallic":0.4,"roughness":0.25,"emissive":[0.2,0.8,3]},"normal_strength":0,"normal_flip_y":false}},"environment":{"enabled":true,"intensity":1,"rotation_degrees":30},"post":{"enabled":true,"bloom":true,"exposure_ev":0,"threshold":1,"strength":0.8}}}
{"id":3,"method":"observe","command":"live.visual","input":{}}
'@ | cargo run -p axiom-editor --features desktop --release -- assets assets/scenes/materials.json --control-stdio
```

The first sphere becomes blue/emissive and HDR/bloom/IBL are enabled. The console reports the new actual host parameters. Open Appearance to inspect the material and light values. Close the window to end the process. EOF stops the control worker, not the editor. For interactive clients keep stdin open and read one response per request; stdout is reserved for JSONL, diagnostics use stderr. No server, sockets or provider dependencies.

## Contract

- inspect: discover live plugin and command schemas.
- describe: descriptor for one command.
- observe: only read handlers.
- call: invoke a registered command.
- live.visual: current scalar material settings by loaded asset path, light rig, post, environment, shadow/local/normal switches, asset normal-map availability, editable and can_undo. This observes authoring state, not pixels or GPU completion.
- live.patch_visual: optional sections. Materials merge by path, supplied records are complete values; supplied lighting replaces the rig. All resulting settings validate before commit, so one bad material/light rejects the whole edit. Only already loaded assets may be edited. No file access, shader execution or asset uploads through this bridge. Source files are never modified. Existing Appearance save UI saves materials and lighting (not HDR/IBL switches).
- live.undo_visual: one most recent non-no-op external visual transaction, guarded by exact current-state equality. Rejects if the user or another operation changed visual values or loaded assets after that edit. Not a general history; no redo. Normal scene Undo/Redo remains separate.

Requests use the same JSONL id/method/command/input shape as the headless protocol. Max 65536 bytes per line including newline; oversized line returns an error and closes input. Malformed bounded lines return errors and allow the next request. The worker parses and writes outside the window thread, with one outstanding request and a one-slot queue; the window thread never waits for I/O or a model. Commands run on a window user-event boundary, and return after authoring values are applied, before GPU rendering. Writes are rejected during Play, animation preview and gizmo drags. Native command handling still costs time, so no hard real-time guarantee. The bridge is trusted local opt-in control, not an authenticated sandbox or a network service. Tests exercise validation, atomicity, undo conflicts, read-only enforcement and bounded transport; desktop visual output requires manual verification.

## Next

Expose scene edits through the existing Editor transactions, project-level persistence and runtime game rules; then audio/animation control, visual observations and trusted build/test workflows for new Rust plugins and WGSL. No LLM is required for these foundations.


## v0.31 live scene authoring

```powershell
@'
{"id":1,"method":"observe","command":"live.scene","input":{"limit":2}}
{"id":2,"method":"call","command":"live.edit_scene","input":{"expected_revision":0,"edits":[{"type":"transform","id":1,"transform":{"translation":[-4,2,0],"rotation":[0,0,0],"scale":1.5}},{"type":"add","name":"External sphere","asset":"materials/pbr-0-0.json","transform":{"translation":[4,2,0],"rotation":[0,0,0],"scale":1.5}}]}}
{"id":3,"method":"observe","command":"live.scene","input":{"offset":9,"limit":1}}
'@ | cargo run -p axiom-editor --features desktop --release -- assets assets/scenes/materials.json --control-stdio
```

The initial nine-node material gallery becomes ten nodes. The first sphere moves and grows; the added sphere appears in the hierarchy. Human Undo reverses both edits together, Redo restores both. Live clients can call live.undo_scene and live.redo_scene with expected_revision (from the most recent response). The first successful edit increments revision 0 to 1. Human scene changes, undo and redo also advance the revision. Stale writes fail before mutation. Revision is local to the editor session, not a persistent project identifier.

live.scene reads paginated authored nodes (offset default 0, limit default/max 64), world matrices in column-major order, loaded asset paths, revision, dirty and history flags. live.edit_scene accepts 1..64 ordered edits: add (name, optional parent/asset/transform; ID allocated), replace (complete Node), transform (id and complete Transform), remove_leaf (id). Replacements can change name, parent and asset. Parent must precede child in document order; transforms are local XYZ radians and uniform scale. The full final document is validated before one commit. Removing a parent with existing children is rejected at that step. Only already loaded assets may be referenced. A successful add consumes an ID even if removed later in that batch. No-op document edits do not create history entries. A failed batch does not consume IDs or change history. Writes are blocked during Play, animation preview or gizmo drag. The actual Editor instance is temporarily transferred into the control service at a window event boundary and returned before replying. No file writes or second editor history. Selection/draft is refreshed when the revision changes (unapplied inspector drafts are discarded). Scene and visual undo remain separate. Existing game rules and animation tracks are not rewritten when scene nodes change; incompatibility is detected when starting Play/preview. No new asset loading, project-level saves, or live rule edits yet.


## v0.32 project persistence

External scene and visual edits can be persisted together using the editor's Save new project control or an explicit host-selected --project-output path (saved after successful normal window exit). The external stdio protocol cannot choose arbitrary file paths. Reopen with the same asset root and --project. See [project.md](project.md).


## v0.33 live game authoring

The desktop's actual optional Rules definition is transferred at a request boundary just like the Editor. live.game_rules observes full authored rules, scene_revision and independent rules_revision (starts at zero). live.set_game_rules takes expected_scene_revision, expected_rules_revision and complete rules (or explicit null to disable). Game::new validates the candidate against the actual authored scene before replacement. live.undo_game_rules restores the previous definition once, validating it against the current scene. Both edits increment rules_revision, even for identical replacements. Rules are saved by project snapshots; history/revisions are session-local. No rule-specific human editing UI yet; normal Play uses the new definition on its next start.

live.test_game is a read handler that instantiates a fresh Game and runs up to 120 fixed ticks total across 1..16 segments (ticks and optional boolean left/right/forward/backward). Stops at victory. Reports actual tick, player position, score, target, won, event history and removed scene node IDs. Requires both revisions, at most 64 bodies and 512 scene nodes. It does not modify the authored scene, rules, live Play world or disk. Probes and writes are blocked during Play, animation preview and gizmo drag. The synchronous bounded probe executes at the window event boundary; it can delay a frame, so it is for authoring checks, not per-frame automation. No external language runtime, arbitrary code execution or new dependencies. Larger tests should use a separate headless Rust process.

Example (PowerShell; keep each request on one line):

```powershell
'{"id":1,"method":"observe","command":"live.test_game","input":{"expected_scene_revision":0,"expected_rules_revision":0,"segments":[{"ticks":120,"right":true}]}}' | cargo run -p axiom-editor --features desktop --release -- assets assets/scenes/gate.json assets/games/gate.json --control-stdio
```

The original gate test should return won=true, score=2, removed_nodes=[7,8]. For an edit, inspect live.game_rules, replace the full definition with the key rule's remove-gate action removed, then probe with rules_revision=1: the key is collected but the player cannot pass the gate. Undo with the current revisions restores victory on the same probe. Tests exercise both outcomes, rejection, undo and repeatability.
