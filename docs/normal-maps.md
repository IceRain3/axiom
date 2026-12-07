# Tangent-space normal maps (v0.18)

Run the comparison:

```sh
cargo run -p axiom-render --features gpu --release --example scene3d -- assets assets/scenes/normal-maps.json assets/lighting/normal-maps.json --hdr
```

Both planes contain exactly two triangles, have the same base color, roughness and orientation, and differ only in the optional normal map. The right plane should appear to have tile relief. The left stays flat. G toggles normal mapping globally; J/K rotates the directional light so the simulated highlights should move. The camera starts paused with HDR enabled; use B to disable bloom if necessary. The effect changes shading only, not mesh silhouette, physics or shadow caster geometry.

```sh
cargo run -p axiom-editor --features desktop --release -- assets assets/scenes/normal-maps.json --lights assets/lighting/normal-maps.json --hdr
```

Use Normal maps to compare. The editor does not yet edit texture references in the material itself.

## Manifest

Add an optional block alongside mesh, texture, tint and pbr:

```json
"normal_map": {
  "texture": "textures/tile-normal.ppm",
  "strength": 1.0,
  "flip_y": false
}
```

Strength 0..2 scales tangent XY, 0 disables the map. RGB encodes XYZ in -1..1. Positive X follows increasing imported U; positive Y follows increasing imported V (top-left texture origin). flip_y reverses the green channel for maps using the opposite convention. The normal texture uses the same bounded image decoder and confined root paths as base color; it is uploaded as linear Rgba8Unorm, not sRGB. Absent normal maps keep the old behavior and bind a neutral 1x1 texture. Asset metadata reports normal texture dimensions, strength and flip_y, not file paths.

The fragment shader reconstructs an orthonormal tangent frame using position/UV derivatives, preserving mirrored UV handedness and falling back for degenerate UVs. No tangent vertex attributes or extra mesh triangles. The map influences direct and environment lighting; directional shadow bias continues to use the geometric normal. The normal sample uses explicit LOD 0, and currently there are no normal-map mipmaps or anisotropic filtering. Derivative frames are not MikkTSpace, so assets baked against a different tangent basis may show seams. No parallax or displacement. No new dependencies. Tests cover import, validation, metadata and WGSL parsing; actual GPU visual quality requires hardware testing.
