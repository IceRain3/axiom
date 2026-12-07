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
