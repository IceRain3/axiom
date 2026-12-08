# Editor foundation (v0.10)

Run the optional desktop editor from the repository root:

```sh
cargo run -p axiom-editor --features desktop --release
```

The editor opens the bundled scene. Select a node in Hierarchy, change its name, translation, rotation, scale, parent or asset in Inspector, then click Apply changes. Revert draft discards unapplied inspector input. Drag inside the GPU viewport to orbit and scroll to zoom. Selected renderable nodes use a highlight tint. Add empty or add a loaded asset as a child of the selected node (or as a root if none is selected). Delete leaf refuses nodes with children. Undo and Redo store up to 32 validated document snapshots per direction.

Save new file uses the explicit path in the bottom bar and refuses to overwrite an existing file. Only applied edits are saved. To load another scene, close the editor and run:

```sh
cargo run -p axiom-editor --features desktop --release -- assets edited-scene.json
```

No automatic writes to the original document. Closing with unsaved applied changes prints a warning to stderr, but there is no confirmation dialog yet.

The editor crate's transaction layer builds without desktop dependencies. The desktop feature uses egui 0.31 with winit and the existing wgpu 24 renderer. The scene and UI render in the same window and share the GPU device. The asset list shows assets referenced by the document when it opened; importing new resources, live reload, simulation play/stop, physics binding, picking, gizmos and general component editing are planned. The existing headless and GPU examples remain separate. No LLM is used.

## v0.11 selection fix

Parent and asset choices are now persistent inline lists instead of transient combo popups. Click Parent or Asset to expand its list, choose an entry, and click Apply changes. Hierarchy rows and scroll areas have explicit widget IDs. Switching the selected node closes the choice lists. Selection confirmed on Windows / NVIDIA RTX 5070.

## v0.11.1 hierarchy fix

Hierarchy now traverses actual parent relationships in depth-first order, independent of JSON storage order. Each parent's descendants appear immediately below it. Arrow buttons expand/collapse subtrees without changing selection. Node IDs remain the widget identity. Selecting or adding a node expands its ancestors. Scene serialization, transforms and undo history are unchanged.

## v0.11.2 viewport interaction and play mode

Click an object in the viewport to select it; click empty space to clear selection. Picking uses the closest ray intersection with mesh-local bounding boxes, not triangles. Drag empty viewport space to orbit and scroll to zoom. Select Move, Rotate or Scale in the toolbar, then drag a colored axis endpoint. Move is parent-local; Rotate edits the indicated local Euler component; Scale is uniform on every axis. These are screen-space drag handles, not full 3D rotation rings or snapping tools. During dragging a validated preview scene is shown; releasing commits one undoable transform transaction. Invalid transforms are discarded. Focus loss discards the preview. Unapplied Inspector fields are not included in the drag.

To edit and play the collection game, supply the matching rules file:

```sh
cargo run -p axiom-editor --features desktop --release -- assets assets/scenes/collect.json assets/games/collect.json
``

Body nodes without assets show collider-sized cube proxies when rules are loaded. Click Play to instantiate a fresh Game from the applied document; WASD moves the player, score appears in the toolbar. Editing is disabled during play. Stop discards the runtime world and returns to the authoring scene. Play is unavailable without a rules file; arbitrary game rules and collider editing are not yet supported. All scene changes remain unsaved until Save new file. No model or networking is required.

## v0.20 appearance editor

Open the bundled material gallery (no external models needed):

```sh
cargo run -p axiom-editor --features desktop --release -- assets assets/scenes/materials.json --ibl
```

Enable Appearance in the toolbar. Select an asset in its list (selecting a renderable scene node also selects its asset). Change linear RGB tint, PBR enable, metallic, roughness, emission, and normal map strength/green-channel direction if the asset already has a normal texture. Changes are shared by all nodes referencing that asset. Reset material to source restores the loaded manifest values. While the Appearance window is open, selected meshes display their real tint rather than the selection highlight; gizmos still identify selected nodes. GPU material uniform updates happen only when values change; no mesh or texture reload.

Expand Directional light to edit direction, color and intensity. Add point or spot lights (up to eight), edit world position, color, range, intensity and cone, or remove a light. All material and light candidates are validated before replacement. Invalid candidates leave the prior state unchanged. Local lights toggle is a preview-only control. Appearance edits are disabled in Play mode.

Save new appearance writes a version-1 JSON sidecar containing scalar material settings and the light rig. It refuses to overwrite an existing file, and never modifies source manifests, scene files or textures. It is separate from scene Save As and scene Undo/Redo. Restore when opening the same asset root/scene:

```sh
cargo run -p axiom-editor --features desktop --release -- assets assets/scenes/materials.json --appearance appearance.json --ibl
```

When both --lights and --appearance are supplied (in that order), the sidecar light rig wins. Sidecar asset keys must already be loaded in the scene. The sidecar does not persist post-processing, environment, shadow or preview toggles. No per-node material overrides, material creation, texture replacement, live resource import, unified appearance history or dirty-state tracking yet. Save appearance explicitly before closing; a scene save is not an appearance save. No new external dependency families. Native APIs MaterialSettings and Renderer3d::set_material/material are available to hosts; tint remains per-instance input. Actual interaction and rendering require desktop validation.


## v0.21 asset browser

Run the default editor:

```sh
cargo run -p axiom-editor --features desktop --release
```

Enable Asset Browser. The catalog scans the active asset root on open or explicit Refresh, not every frame. Search matches relative manifest paths case-insensitively. Select e.g. materials/pbr-0-0.json, then Load (cache only) or Add to scene (load if necessary and add a node under the selected parent, or root when no selection). The asset appears in the existing loaded asset list and can be assigned in Inspector or edited in Appearance. Node insertion uses the existing Undo/Redo transaction. Save new file records the scene references as before. Appearance saves now include only assets referenced by the committed scene, so unused loaded resources do not prevent reopening the sidecar with that saved scene.

The host catalog is bounded to 4096 directory entries, 512 manifests and depth 8. It skips symbolic links, confines canonical paths to the active root and inspects only bounded JSON manifests with valid scalar properties and existing referenced files. It does not decode geometry or images until Load/Add; invalid binary payloads can still fail at load. Scanning is synchronous and explicit. Loading is synchronous and uploads once per editor asset path. The current 16-bundle cache limit remains, resources stay resident for Undo/Redo until closing, and Refresh does not hot-reload existing resources. There are no thumbnails, filesystem writes, external glTF conversion UI, drag-and-drop or eviction yet. No model or new dependency is required.


## v0.23 animation preview

Use the optional --animation clip.json argument before --hdr/--ibl. The Animation window supports playback, scrubbing, reverse, looping and restoring the original scene. See [animation.md](animation.md).


## v0.32 project snapshots

The bottom status panel offers a separate Save new project action. It saves the complete committed authoring snapshot, not the current simulation or animation preview. See [project.md](project.md) for reopen and optional save-on-exit commands.
