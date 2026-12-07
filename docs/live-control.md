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
