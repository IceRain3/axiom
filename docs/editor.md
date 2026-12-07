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