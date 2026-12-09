# Project snapshots (v0.32)

The version-1 JSON project is a portable authoring document, not a packaged executable or a runtime checkpoint. It stores the complete scene document, persistent node ID high-water mark, loaded material settings (including cached unused assets), light rig, HDR/bloom, environment, shadow/local/normal switches, camera orbit and culling, optional game rules and optional transform animation clip. Existing source scenes and asset manifests remain unchanged. Meshes and images are referenced by their native manifest paths; supply the matching asset root when reopening. No absolute root path is stored.

## Save and reopen

Open the editor normally, edit the scene or visual settings, then use Save new project in the bottom status panel. The default destination is edited.ascene. Choose a new filename if one already exists. Standalone scene Save new file and appearance saves still work independently; project saving does not update the standalone scene's saved baseline or clear undo history.

```powershell
cargo run -p axiom-editor --features desktop --release -- assets --project edited.ascene
```

Project reopen restores authored values, not the history or current play state. Revision resets to zero; allocated node IDs remain reserved using the saved watermark. Animation starts stopped. For noninteractive authoring tests, specify a new output file on the host command line. The final committed authoring state is written after normal window exit (not after a renderer error):

```powershell
'{"id":1,"method":"call","command":"live.edit_scene","input":{"expected_revision":0,"edits":[{"type":"add","name":"Saved sphere","asset":"materials/pbr-0-0.json","transform":{"translation":[4,2,0],"rotation":[0,0,0],"scale":1.5}}]}}' | cargo run -p axiom-editor --features desktop --release -- assets assets/scenes/materials.json --project-output demo-project.ascene --control-stdio
cargo run -p axiom-editor --features desktop --release -- assets --project demo-project.ascene
```

Place --project-output after scene/rules/lighting/appearance/animation arguments and before trailing boolean flags. The project input form accepts its saved settings, not --hdr/--ibl overrides. A host-selected output is also supported on reopen. No remote file command, automatic overwrite, autosave or in-place project reload. Saving is explicit synchronous host I/O (at button click or after the event loop); ordinary frames do not save or serialize the project. A failed write may leave a partial new file. Check the console/status for success. Save-on-exit is opt-in and persists only committed state, even if a preview is active; a successful individual command is not disk persistence.

## Validation

Project data is bounded to 8 MiB and retains existing native asset/node/clip/rule limits. All material keys must be relative manifest paths; each scene asset must have a material entry. On load, existing AssetStore confinement and decoding checks apply, and normal map settings are validated against the loaded textures. Game rules and animation target IDs must instantiate against the authored scene; incompatible edits cause project save to fail rather than producing a knowingly invalid document. Animation intermediate poses are still validated during sampling. Project does not embed resource bytes, runtime entities, current simulation tick, audio playback, UI draft/selection, undo/redo history or LLM session data. No new dependencies. Tests cover roundtrip, node IDs, invalid references, game/animation definitions and no-overwrite behavior.

## Headless native project API (v0.42)

The existing version-1 format is unchanged. `axiom_project::{Project, View, Visual}` is the canonical model; the editor's previous public paths remain compatibility re-exports. No new third-party dependencies. `Project::validate_assets(root)` validates the document, resolves and decodes each material manifest through a fresh native AssetStore, checks real normal texture availability and returns the validated asset capability map. It performs bounded synchronous host I/O, not frame-loop work. A separate cache can still be prepared by a shipping host.

```powershell
cargo test -p axiom-project
cargo run -p axiom-cli --features project -- project validate assets edited.ascene
cargo run -p axiom-cli --features project -- project roundtrip assets edited.ascene copy.ascene
```

Validation reports node and material counts as JSON. Roundtrip refuses an existing output, checks asset data before writing and keeps the original file unchanged. These are explicit local host CLI operations, not agent-exposed file commands. Missing or invalid assets, incompatible normal-map settings and invalid scene, rules or animation fail with a nonzero exit code. This does not save runtime entities, mixer voices, input maps or arbitrary plugin state.

## Standalone project player (v0.51)

Project::from_scene creates an authoring snapshot with the scene, high-water mark, native rules/animation and material settings decoded from real manifests. Project::play_desktop (optional desktop feature) starts the same validated GameRuntime and opens the reusable axiom-game::desktop::DesktopGame host. The host resolves all authored asset paths (including objects restored by reset), validates material overrides before opening the window, and applies the saved camera, culling, lighting, local-light enable flag, environment, HDR/bloom, shadow enable and normal-mapping settings to Renderer3d. Render objects come from the authoritative simulation and compiled transform pose. The standalone player does not require the editor, LLM or network.

```powershell
cargo run -p axiom-project --features desktop --release --example play_project
cargo run -p axiom-project --features desktop --release --example play_project -- assets edited.ascene
```

With no arguments the example constructs the bundled Gate project in memory. WASD moves, Space pauses, R resets, Escape exits. Saved projects may omit game rules: the native runtime starts without a predefined player, objective or physics bodies. The saved authoring camera is used as the current static game view; a gameplay camera controller is future work. Audio-device output is not yet attached to this window. Startup currently validates assets, then loads the used bundles again into the desktop host; this is bounded setup I/O, not frame-loop work. Tests verify manifest defaults and mapping of visual settings without GPU. Hardware verification remains necessary.

The optional desktop-audio feature supports an explicit AudioDefinition sidecar via Project::play_desktop_with_audio. See [audio.md](audio.md). Existing projects remain compatible and silent by default.

## Runtime preflight (v0.66)

A project with game rules validates its animation through GameSetup, rejecting a clip that affects a physics body or its ancestors at save/open rather than only when play begins. Animation-only authoring documents retain ordinary clip validation. Additional native spawn assets selected by a setup callback are decoded under the explicit root before GameRuntime plugin composition and lifecycle Start. Project-stored assets retain their existing material validation.

The default System UI uses native file dialogs and `.ascene` filenames (v0.77.1). This is only an extension change; the versioned JSON schema and support for legacy filenames are unchanged.

Deletion stages a complete validated project candidate, retaining resource files and unrelated components. Rules v4 represents portable physics-only scenes (player 0, no script or pickups). A v1/v2 project that loses its required player or last objective through confirmed authoring deletion converts to v4 while retaining remaining body definitions. Explicit native v3 still requires a custom linked player. The outer .ascene project format remains version 1; older engines cannot load newly authored rules v4.

Collider authoring reuses Rules.bodies (world-space half extents, box/sphere shape, dynamic flag and collision filter). Project::stage_collider stages additions, edits and removals, validates the complete candidate and preserves unrelated data. Rules v4 enables authored physics without a player or objective. The authoring host confirms destructive collider removal, including player-rule conversion. No new outer project fields or dependencies.

Optional `scripts` maps authored node IDs to relative `.rhai` assets. Missing field preserves older project loading. Files are bounded UTF-8 under the canonical asset root. `Project::stage_script_conversion` preserves bodies in rules v4 while explicitly dropping old player/pickup/script bindings. `Project::stage_script` validates references. Scripted leaves cannot have overlapping animation. Project save stores references, not source; Builder includes the actual files. See docs/scripting.md.

Optional `surfaces` contains named shared material definitions and node-to-material assignments. Missing field preserves original mesh default rendering. Definitions choose standard/legacy/unlit/custom shader mode, optional albedo/normal/metallic/roughness textures, scalar PBR and normal settings, tint and custom WGSL asset path. Names/paths are validated, assignments reference existing mesh nodes, and real texture/shader resources are validated at project boundaries. Deletion removes the assignment, not the shared material. No external material file is written; definitions live inside the .ascene snapshot, and Builder copies referenced files.
