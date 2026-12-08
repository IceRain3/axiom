# Transform animation (v0.23)

```sh
cargo run -p axiom-editor --features desktop --release -- assets assets/scenes/animation.json --animation assets/animations/demo.json --ibl
```

The Animation window opens automatically. Play clip starts a four-second loop with an orbiting sphere, bouncing/rotating pyramid and changing sphere scale. Pause freezes the pose; Time scrubs the clip and pauses it; Speed supports reverse and zero; Loop controls wrapping. Stop preview restores the authored scene. Closing the window also stops preview. Game Play and scene mutation controls are disabled during preview; orbit and zoom remain available. No source scene changes, history entries or save operations are created by sampling. The clip is a separate host-selected JSON file.

## Native API

axiom-animation is independent of graphics and device access. Clip has version 1, name, duration (0.01..600 seconds), tracks (up to 256 unique scene node IDs), and up to 16384 total strictly ordered keyframes. Each key stores a full native local Transform and time. Step holds the preceding key; Linear interpolates translation and uniform scale linearly and rotation with shortest-arc quaternion SLERP converted back to XYZ Euler. Before/after key endpoints hold the nearest key. Full revolutions need intermediate keys (e.g. quarter turns). Clip files are bounded to 2 MiB. Player validates the clip and target IDs, tracks time, looping, speed (-4..4), play/pause/stop, seek and explicit advance. Looping wraps time; nonlooping stops at endpoints. Player::pose produces a separately validated Scene from the authored base and applies parent-child propagation. Invalid composed world transforms or missing nodes return errors, not partial mutations. Validation of the initial pose does not guarantee all intermediate poses; each sample is validated.

## Limits

This milestone supports one clip at a time, object transforms only. No glTF animation import, bones, skinning, morph targets, blending, animation state machines, runtime game scheduling, reflected animation commands or keyframe editing UI yet. The preview clones and validates a scene when time changes, intended for small authoring scenes rather than large-scale runtime animation. No additional external dependencies. Tests verify interpolation, hierarchy, playback and the bundled clip; visual behavior requires desktop testing.


## v0.35 native animation control

AnimationPlugin depends on ScenePlugin and owns one optional Player. The CLI feature animation enables both. Commands animation.set_clip, animation.clear, animation.status, animation.clip, animation.control and animation.pose expose clip replacement, playback and observation. Playback advances only when explicitly requested; the control operation validates a candidate pose before replacing playback state. Pose supports an optional sample time and pages of up to 64 nodes with local transforms and column-major world matrices; it never changes the authored scene or playback. Native Player::sample_at samples without changing playback time or cloning the clip. If the authored scene changes and invalidates targets, pose/control fail; clear or a valid replacement recovers. No per-frame JSON work, UI dependency or new external dependencies. The existing editor uses the same native Player implementation but does not yet share the headless plugin's service instance. One clip only, no skinning, blending or game scheduling yet.

```powershell
cargo run -p axiom-cli --features animation --release -- animation sample assets/scenes/animation.json assets/animations/demo.json 1
```

At one second, node 2 is near world (0,1,-3), node 3 is at (-3,3,0), node 4 has local scale 1.0. Float roundoff is expected. The file-based sample uses a numeric time argument, no JSON quoting needed.


## v0.38 native two-clip blending

`blend_pose(scene, a, time_a, b, time_b, weight)` takes two validated Players, independent sample times in each clip's duration, and a finite weight in [0,1]. It samples the union of tracks, blending a missing track against that node's authored transform. Translation and uniform scale interpolate linearly, rotation uses shortest-arc quaternion SLERP. Weight zero and one preserve the corresponding local sample exactly. Untouched nodes remain authored. Both clips' targets must exist even at endpoint weights. The final local transforms are propagated through the hierarchy and validated as one Scene; two valid endpoint poses can still produce an invalid intermediate composed scale or position, which returns an error. No mutation of the base scene or playback clocks, no JSON in the native blend function. It allocates a bounded track lookup and a separate validated scene, not an allocation-free runtime skeletal mixer. The caller supplies progression of the weight over time. No automatic transitions, additive layers, bone skinning or animation state machine yet.

The reflected read command animation.blend_pose blends the active clip with a supplied second clip, requiring clip, time_b and weight, with optional time_a (defaults to current playback time), offset and limit (default/max 64). The second Player is temporary and validates its initial pose. The command does not advance playback. CLI supports two files or the same file at different times:

```powershell
cargo run -p axiom-cli --features animation --release -- animation blend assets/scenes/animation.json assets/animations/demo.json 0 assets/animations/demo.json 1 0.5
```

Expected node 2 world position approximately (2.12132,1,-2.12132), node 3 local position (-3,2,0), node 4 scale 0.75. No new dependencies or editor UI changes. Tests cover endpoints, hierarchy, disjoint tracks, shortest rotation, invalid inputs and composed poses, and immutable reflected observation.

## Runtime transform animation (v0.48)

RuntimePose compiles a validated clip against a fixed scene topology, resolving track and parent indices at setup. It retains two preallocated matrix buffers, samples local transforms and composes world matrices in parent-first order. A successful sample swaps buffers; invalid composed poses leave the previous clock and published matrices unchanged. No scene cloning, JSON, or map construction during sampling. The existing authoring Player and blend_pose interfaces remain unchanged.

GameSetup::set_animation installs a clip for the actual playable game before its reset checkpoint. Project::start_game uses the saved clip when present. The game advances the animation with its fixed simulation tick and stops at victory. Pause freezes advancement and reset restores time zero. Non-body node positions, pickup checks, proximity rules and render extraction use the sampled matrices. Audio bindings observe these same positions. Tracks that affect a physics body directly or through an ancestor are rejected at setup, rather than silently moving a visual mesh away from its collider. No skeletal skinning, animated colliders, cross-fades or topology changes in this runtime pose yet.

Tests compare compiled poses against authoring samples, verify buffer reuse and failed-sample rollback, and cover game pause/reset, render extraction and body-track rejection.

## Native mesh skinning (v0.54)

The optional axiom-animation skin feature adds SkinPlayer and SkinDefinition. A validated Scene describes the rig in common mesh model space; a Clip targets rig node IDs. Up to 256 unique joint nodes and four normalized nonnegative weights per vertex are supported. Inverse bind transforms are computed from the rig's authored world matrices. Linear-blend skinning uses joint pose times inverse bind; normals use the weighted inverse-transpose transforms and are normalized. UVs and index topology are unchanged. Reusable CPU buffers publish only a fully valid sample; invalid samples preserve the previous vertex output and time. No mesh/scene cloning during sampling. Nonuniform bone scale, morph targets and arbitrary glTF inverse bind matrices are not supported.

Renderer3d::update_mesh_vertices accepts a same-count vertex array, validates it and updates the existing GPU vertex buffer and bounds; indices, textures, material and handle are retained. The renderer reuses a staging vector after capacity growth. This is CPU skinning with GPU upload, not GPU bone-palette skinning. DesktopGame::with_skin installs a native binding per asset batch; instances of that batch share a pose. It derives looping clip time from the actual game world tick, so pause, victory and reset follow gameplay. Colliders remain independent of deformation. The host chooses rigs/weights explicitly; the project schema and glTF importer are unchanged.

```powershell
cargo test -p axiom-animation --features skin
cargo run -p axiom-project --features desktop --release --example play_project -- --skin
cargo run -p axiom-project --features desktop-audio --release --example play_project -- --audio-skin
```

The integrated Gate fixture deforms the key mesh until collection and restores it at reset. Tests cover inverse-bind and weighted rotation, normal transformation, UV preservation, buffer reuse, validation and bounds. Actual GPU upload and visible deformation are hardware acceptance checks.

## Native glTF skin import (v0.60)

Enable axiom-animation/gltf-skin. gltf_skin::load takes a host-selected glTF/GLB path, zero-based mesh node index and animation index. The bounded source reader confines external files to the source directory, checks buffer/accessor bounds and rejects sparse accessors and required extensions. Geometry is decoded directly into native indexed buffers without OBJ conversion, preserving the vertex-to-weight mapping. The skin uses explicit source inverse bind matrices (identity when omitted) and the static inverse mesh-node world transform. SkinPlayer evaluates the imported joint pose in mesh-local space. One opaque, single-sided triangle primitive, four influences, uniform positive local scale, selected LINEAR or STEP animation are supported. Channels targeting the same node must share times and interpolation; animated mesh ancestry, morphs, cubic channels and unsupported material texture channels are rejected explicitly. Optional base/normal textures and scalar PBR are supported. Vertex colors/tangents are not imported.

The optional DesktopGame::with_imported_skin replaces one authored asset batch and its material with imported in-memory data. Node placement and physics remain those of the authored game. Every instance of the batch shares a pose. The original static converter is unchanged; this is not yet a persisted multi-primitive glTF project package.

```powershell
cargo test -p axiom-animation --features gltf-skin
cargo run -p axiom-project --features desktop-gltf-skin --release --example play_project -- --gltf-skin assets/gltf/skin.gltf 2 0
```

The original bundled fixture verifies joint index/weight preservation, inverse bind and rotation deformation. Real GPU rendering and larger Blender-exported assets require hardware acceptance.
