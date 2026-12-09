# Scene foundation (v0.9)

The axiom-scene crate provides a versioned authoring document, independent of GPU, physics and LLMs. Nodes have document-local positive IDs, names, optional parent IDs, optional asset manifest references and local transforms. Missing transforms default to identity. Parents must precede children in document order; this prevents cycles, makes loading a single forward pass and limits depth to 32. The scene has at most 4096 nodes. A local transform uses XYZ Euler angles in radians, positive uniform scale and translation; world matrices are cached as parent * local. Uniform scale avoids shear in the current renderer. The low-level `Scene::reparent` operation preserves local coordinates. The editor uses the transactional `Scene::reparent_preserving_world` path: it adjusts local position/rotation/uniform scale to preserve the moved object's world matrix and all descendant world poses, then emits a stable parent-first depth-first document. Non-uniform scale/shear is not representable and causes an atomic rejection.

## Run

```sh
cargo run -p axiom-render --features gpu --release --example scene3d
cargo run -p axiom-cli --features scene -- scene validate assets/scenes/demo.json
cargo run -p axiom-cli --features scene -- scene roundtrip assets/scenes/demo.json my-scene.json
```

The viewer opens the bundled 32-node scene (two groups and 30 visible child nodes using pyramid and octahedron meshes). Space pauses the camera orbit, arrows and +/- adjust the view, Home resets and Esc exits. To open another document, pass `-- <asset-root> <scene-file>` to the scene3d example. The roundtrip command writes a new file only and refuses to overwrite an existing file; it is not crash-atomic saving.

## Command API

```sh
cargo run -p axiom-cli --features scene -- serve
```

Send one request per line:

```json
{"id":1,"method":"call","command":"scene.replace","input":{"version":1,"nodes":[{"id":1,"name":"Root"},{"id":2,"name":"Child","parent":1,"asset":"demo.json","transform":{"translation":[2,0,0],"rotation":[0,0,0],"scale":1}}]}}
{"id":2,"method":"call","command":"scene.set_transform","input":{"id":1,"transform":{"translation":[3,0,0],"rotation":[0,0,0],"scale":1}}}
{"id":3,"method":"call","command":"scene.world_matrix","input":{"id":2}}
{"id":4,"method":"call","command":"scene.export","input":{}}
{"id":5,"method":"call","command":"scene.reparent","input":{"id":2,"parent":null}}
```

Request 3 returns a column-major matrix whose last column is [5,0,0,1]. Invalid changes do not replace the current scene. File access is host-only, not exposed by reflected commands. Asset references are validated as relative paths but actual existence is checked by the viewer's asset store. IDs persist in a document, not across unrelated documents.

## Rendering

The renderer owns a default mesh plus up to 16 uploaded bundles, a common pipeline, depth attachment, camera uniform and shared instance buffer. Each batch uploads its instances into a distinct range; one indexed draw per nonempty batch uses that range. Resources are uploaded once before the view loop. Existing cube and physics examples remain compatible. The viewer groups instances by manifest path and uses cached world matrices directly, without JSON in the rendering loop.

## Limitations

This is an authoring scene service, not yet a full ECS serialization or physics binding. The CLI and viewer are separate processes. Scene changes rebuild the small hierarchy; there is no incremental dirty propagation, multi-user editing, undo stack, editor UI, scene-wide checkpoint or live reload. No arbitrary nonuniform scaling, glTF or PBR. Scene loading is limited to 4 MiB. GPU and scene limits are prototype limits, not performance results.
