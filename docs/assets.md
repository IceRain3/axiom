# Asset foundation (v0.8)

A native Rust CPU importer and cache, independent of graphics, physics and models. OBJ parsing uses tobj; image decoding uses image with PNG, JPEG and PNM enabled. The included pyramid and checker texture are original project assets.

```sh
cargo run -p axiom-render --features gpu --release --example asset3d
```

The example displays 25 instances of a textured pyramid. Existing 2D, cube and physics examples remain available. Space pauses rotation, arrows orbit/zoom, +/- zoom, Home resets and Esc exits.

## Import your own asset

Export a triangulated OBJ with vertex normals and UV coordinates. Do not include an mtllib declaration: this milestone uses an Axiom JSON material manifest, not MTL. Place the OBJ and PNG/JPEG texture in an asset root. Example manifest:

```json
{"mesh":"models/my_model.obj","texture":"textures/albedo.png","tint":[1,1,1,1]}
```

All paths are relative to the supplied asset root, not to the manifest directory.

```sh
cargo run -p axiom-render --features gpu --release --example asset3d -- assets custom.json
```

The demo uses the material tint as the instance color. The renderer samples the texture in sRGB format, applies basic directional lighting, and ignores alpha (opaque pass). OBJ groups are merged into one indexed mesh. UV V is flipped on import.

## API and resource lifetime

AssetStore::load(root, manifest) returns a local numeric ID and caches the result by canonical manifest path. AssetStore::get returns Arc<Asset>; repeated loads return the same ID. AssetPlugin registers a store and the read-only assets.list metadata command. No remote or agent-callable file loading is exposed. Host callers select the root and manifest explicitly. Canonicalization rejects traversal and symlink targets outside the root; this is not a filesystem sandbox and does not defend against concurrent hostile filesystem changes.

Limits: 16 bundles, 250,000 vertices and 750,000 indices per mesh, 2048 pixels per texture dimension, 8 MiB OBJ and 16 MiB encoded texture. Image decoder allocation limits are best effort. No eviction or hot reload yet; reload requires a new cache. Asset metadata and resources are outside World checkpoints.

Renderer3d::new_with_asset uploads mesh and texture once; subsequent frames upload only instances and camera. The existing Renderer3d::new uses the cube and a white fallback texture. One geometry/material texture per renderer is supported; mixed meshes in one scene, asset references on ECS entities, mipmaps, glTF, material graphs, PBR and async streaming remain future work.

## v0.9 update

Renderer3d now supports upload_asset and render_batches, with up to 16 additional GPU bundles and one shared instance buffer. Existing single-mesh calls remain compatible. See [scenes.md](scenes.md) for persistent asset references and multi-mesh scenes.

## v0.13 update

An optional `pbr` manifest block selects the metallic/roughness path; legacy manifests remain valid. See [materials.md](materials.md).

## v0.19 update

The optional host-side glTF/GLB converter exports native OBJ/material bundles and a scene document without changing the existing runtime loader. See [gltf-import.md](gltf-import.md).

## Resource lifetime (v0.45)

Native hosts can call `AssetStore::reload(root, manifest)` to decode a candidate and replace the cached bundle under its original ID, or load a previously uncached manifest. Cache identity includes canonical root and manifest path. A failed decode leaves existing data unchanged. `unload(id)` removes cache ownership and the path mapping; existing Arc readers remain valid, and a later load receives a new monotonic ID. The 16-bundle cap applies to current cache entries, not bytes retained by external Arc readers.

Renderer3d supports `unload_asset(handle)`, `replace_asset(handle, &asset)` and `loaded_mesh_count()`. Handle zero is permanent (the default mesh or the initial supplied asset). Other handles are monotonic and never recycled; there are at most 16 additional live meshes. Replacing a mesh constructs the candidate before replacing the old value and restores its manifest material settings; hosts may reapply authoring overrides. Invalid handles, including unloaded handles, return errors even for empty draw batches. wgpu retains submitted resources as necessary. This does not guarantee recovery from device loss or driver failures, and physical GPU memory may be released later.

Reloading CPU data does not automatically replace GPU resources. The trusted host coordinates these two steps, updates bindings, and stops submitting unloaded handles. No file watcher, frame-loop file I/O, automatic eviction or third-party dependency is introduced. Tests cover failed reload, retained readers, ID nonreuse and bounded mesh handle behavior without opening a device; visual replacement requires hardware testing.

## Native bundle preflight (v0.67)

Mesh::validate checks triangle topology, vertex/index budgets, index range, finite bounded position/normal/UV and nonzero normals. Asset::validate checks decoded textures and manifest material compatibility, including a declared normal map with no corresponding texture even when its strength is zero. File-decoded bundles, direct glTF skin primitive import and native GPU upload/replacement use this contract. Invalid native data is rejected before GPU allocations. Asset::payload_bytes and AssetStore::resident_payload_bytes report logical current decoded vertex/index/RGBA payload, not total process memory or outstanding Arc readers after reload/unload. No new asset format or streaming dependency.
