# Static glTF / GLB import (v0.19)

## Try the original bundled fixture

The output root must not exist; choose a different name for repeat conversions. It contains scene.json, generated OBJ meshes, material manifests and decoded/re-encoded PNG textures. The fixture has one group and three cube nodes, two distinct bundles (one textured blue, one copper), and one shared mesh reference. The report counts unique geometry triangles, not instanced triangles. The viewer can open the same output using scene3d with the output root and scene path. Conversion does not overwrite the source or an existing output directory. A failed disk write can leave a partial new output directory.

## Blender

The importer uses the default or first glTF scene, preserves parent-child order, converts quaternion/matrix transforms to native XYZ Euler and positive uniform scale, and shares repeated mesh primitives. Multiple material primitives become separate children. Geometry is static indexed or non-indexed triangles; normals are required, UV0 can be omitted for untextured primitives. Source glTF UV V is converted for the native OBJ loader. No axis swizzle. The material uses base color factor and PNG/JPEG texture, scalar metallic/roughness/emissive factors and optional normal texture/scale. Roughness is clamped to native minimum 0.045. Texture sampler options use Axiom's repeat/linear defaults.

## Limits

Up to 64 MiB source/buffer data and converted package, 16 distinct primitives, 4096 scene nodes, 32 hierarchy levels, existing 250k vertices/750k indices and 8 MiB converted OBJ per bundle, 2048 pixels per image dimension and 16 MiB encoded texture. External paths are confined to the source directory; plain relative paths and bounded base64 data URIs only. URLs, percent-encoded paths and path traversal are rejected. This is not an OS sandbox. The parser and image decoder are dependencies, not a fully hardened untrusted-file sandbox.

Rejects required extensions, animation, skinning, morph targets, non-triangle primitives, sparse vertex/index accessors, nonopaque materials, textured non-UV0, nonuniform/negative/sheared transforms and excess native limits. Source cameras, optional extensions, vertex colors, source tangents and unsupported material texture channels are not imported (reported warnings where present). No full glTF material parity, sampler modes, texture transforms, embedded lights, skeletal animation, mesh compression, arbitrary node scales or automatic camera framing. Source glTF material parameters may not render identically in Axiom. Import is a host tool, not an external-agent file command. New native files can be used without the importer feature. Tests cover embedded glTF, GLB, native cache roundtrip and resource rejection; actual Blender-export compatibility and GPU visuals need local testing.
