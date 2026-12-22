# Model import: glTF / GLB / FBX

Drop a file into the Project window or the Scene; the result is a prefab with native meshes, materials and clips.

## What is read

The importer uses the default or first glTF scene, preserves parent-child order, converts quaternion/matrix transforms to native XYZ Euler and positive per-axis scale, and shares repeated mesh primitives. Multiple material primitives become separate children. Geometry is static indexed or non-indexed triangles; normals are required, UV0 can be omitted for untextured primitives. Source glTF UV V is converted for the native OBJ loader. No axis swizzle. The material uses base color factor and PNG/JPEG texture, scalar metallic/roughness/emissive factors and optional normal texture/scale. Roughness is clamped to native minimum 0.045. Texture sampler options use Axiom's repeat/linear defaults.

## Skeletons and animations

Skinned meshes keep their bones: each skinned primitive gets a `skin-N.askin` file (joint node paths from the model root, inverse bind matrices and four influences per vertex, in the native mesh's vertex order) and its manifest names it (`"skin"`). A skinned mesh ignores its node transform and residual scale, as glTF specifies. Each glTF animation becomes `anim-N.aanim`: translation, rotation (quaternion) and scale channels with their own key times, addressed by node path (`Armature/Hips/Spine`) rather than id, so every placed copy of a model animates its own bones. Step and linear keys are kept; cubic-spline keys keep their values and play linearly. Keys with bad times or values are dropped; accessors of the wrong shape are skipped with a warning (the glTF reader would otherwise panic). Node names under one parent are made unique (`Bone (2)`) and `/` becomes `_`, so paths are unambiguous. Bones that were skipped (zero scale) follow the first bone with a warning. Limits: 256 bones per skin, 2048 channels and 400 000 keys per clip, 1 hour, 64 clips per Animator.

In the editor the model's root gets an **Animator** with all its clips (see [wasm-plugins.md](wasm-plugins.md)); nodes without meshes (bones) are empty objects. Models imported before this version must be imported again (delete the `.aprefab` and the model folder, then drop the model in).

## FBX and Mixamo

`.fbx` files (binary or ASCII; Mixamo, Blender, Maya, 3ds Max exports) are read by [ufbx](https://github.com/ufbx/ufbx) — an editor-only C library; games never link it, and CI checks that. Units become meters and axes right-handed Y-up, so characters arrive upright at their real size. The output is the same package as glTF: hierarchy, OBJ meshes per material, materials with base colour, normal maps and embedded or neighbouring textures (never other folders), skins with up to four influences per vertex, and one clip per animation take baked at the source key rate with key reduction. Takes with generic names (`mixamo.com`, `Take 001`) are named after the file, so `Running.fbx` gives a clip called "Running". Blend shapes are reported and skipped. A file with only animation (Mixamo "Without Skin") imports as clips and a bare skeleton prefab.

Mixamo workflow, as in Unity:

1. Upload your model to Mixamo (or use one of theirs) and download it once **With Skin** (FBX).
2. Download each animation for the same character **Without Skin**.
3. Drop all files into the project. The character gets an Animator with its own clips; the asset inspector of each animation file lists its clips.
4. In the character's Animator, add clips from the **Клип** list and pick the start clip. Clips find bones by path, or by bone name when the paths differ (`mixamorig:Hips` under `Armature` or at the top).

Clips made for a different humanoid play through **retargeting** (Unity's Humanoid): when a clip's source skeleton (stored in the clip) and the Animator's skeleton both look humanoid but differ in bone names or proportions, each bone takes the source's rotation as a world-space change from its own rest pose, after the target's limbs are turned to point like the source's (T-pose vs A-pose), and the hips move by the source's motion scaled to the target's hip height. Bones are recognised from Mixamo, Blender/Rigify, Unreal, 3ds Max Biped, VRM and Unity names; hips are where the legs meet and the spine runs up to where the arms meet, so only limbs need recognisable names. The Animator inspector marks such clips «Humanoid». Not yet: manual bone mapping, twist correction, IK foot locking, root motion.

**Переимпортировать** in a model's asset inspector (command `reimport_model`) imports it again in place; the previous files come back if the import fails. Use it for models imported before skeletons were supported.

## Limits

Up to 64 MiB source/buffer data and converted package, 128 distinct primitives, 4096 scene nodes, 32 hierarchy levels, existing 250k vertices/750k indices and 8 MiB converted OBJ per bundle, 2048 pixels per image dimension and 16 MiB encoded texture. External paths are confined to the source directory; plain relative paths and bounded base64 data URIs only. Percent-encoded URIs (e.g. `%20` for spaces) are decoded; URLs, drive names, backslashes and path traversal are rejected. A missing or unreadable texture is skipped with a warning; a missing buffer (`.bin`) fails with its name — keep the `.bin` and texture folders next to the `.gltf`, or use a single `.glb`. This is not an OS sandbox. The parser and image decoder are dependencies, not a fully hardened untrusted-file sandbox.

Rejects required extensions (e.g. Draco/meshopt compression; the error names them), sparse vertex/index accessors and excess native limits. Third-party models import leniently, each omission reported as a warning in the import report and the editor Console: morph targets use base shapes, point/line primitives are skipped, strips and fans are converted to triangle lists, blend/mask materials become opaque, missing normals are computed (smooth, area-weighted), second-UV-set textures are dropped, shear and mirroring are baked into a per-node copy of the mesh (normals by inverse-transpose, winding flipped when mirrored). Source cameras, optional extensions, vertex colors, source tangents and unsupported material texture channels are not imported. No full glTF material parity, sampler modes, texture transforms, embedded lights, morph-target animation, mesh compression or automatic camera framing. Source glTF material parameters may not render identically in Axiom. Import is a host tool, not an external-agent file command. New native files can be used without the importer feature. Tests cover embedded glTF, GLB, native cache roundtrip and resource rejection; actual Blender-export compatibility and GPU visuals need local testing.
